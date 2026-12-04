//! The agent loop: the mind chooses tools, the runner runs them, until the
//! agent calls `finish`, spends its budget or reaches its step limit.
//!
//! Every model answer and every tool result is a step in the log, so the loop
//! is just another plan for the [`Runner`]: a crash at any point is resumed
//! from the log. The conversation sent to the model is rebuilt from the log
//! step by step, so a resumed agent continues exactly where it stopped.
//!
//! See `docs/architecture/agent-loop.md`.

use crate::memory::{self, Facts};
use crate::tools::{self, FINISH, Tool};
use crate::{Effect, Outcome, RunError, Runner};
use habitat_minds::{Message, Mind, ModelRequest, ModelResponse, Part, ToolCall, ToolSpec};
use serde_json::{Value, json};

/// Settings for one run of the loop.
#[derive(Debug, Clone)]
pub struct AgentConfig {
    /// Highest step number the loop may reach. Steps already in the log count.
    pub max_steps: u64,
    /// Upper bound on each model answer.
    pub max_tokens: u32,
    /// Summarize older steps once the conversation is larger than this many
    /// tokens (estimated).
    pub compact_at_tokens: u64,
    /// Messages always kept as they are when summarizing.
    pub keep_recent: usize,
}

impl Default for AgentConfig {
    fn default() -> Self {
        Self {
            max_steps: 60,
            max_tokens: 4096,
            compact_at_tokens: 24_000,
            keep_recent: 6,
        }
    }
}

/// How a run of the loop ended.
#[derive(Debug, Clone, PartialEq)]
pub enum AgentEnd {
    /// The agent called `finish`. It is now retired.
    Finished {
        /// The agent's own account of how the goal was met.
        summary: String,
    },
    /// The step limit was reached. Running again with a higher limit continues.
    StepLimit {
        /// The last step taken.
        step: u64,
    },
}

/// What the loop reports while it works.
#[derive(Debug)]
pub enum AgentEvent<'a> {
    /// The mind answered (or its recorded answer was replayed).
    Thought {
        /// Step number.
        step: u64,
        /// Executed, replayed or resumed.
        outcome: &'a Outcome,
        /// The answer.
        answer: &'a ModelResponse,
    },
    /// Older steps were summarized to keep the conversation small.
    Compacted {
        /// Step number of the summary.
        step: u64,
        /// Executed, replayed or resumed.
        outcome: &'a Outcome,
        /// Estimated tokens before.
        tokens_before: u64,
        /// Estimated tokens after.
        tokens_after: u64,
        /// The summary's cost, when known.
        cost_usd: Option<f64>,
    },
    /// A tool ran (or its recorded result was replayed).
    Acted {
        /// Step number.
        step: u64,
        /// The call the model asked for.
        call: &'a ToolCall,
        /// Executed, replayed or resumed.
        outcome: &'a Outcome,
    },
}

/// Everything the loop needs to know about the agent.
pub struct AgentSpec<'a> {
    /// The agent's name.
    pub name: &'a str,
    /// What the agent is for.
    pub objective: &'a str,
    /// When the goal is met.
    pub done_when: &'a str,
    /// The current instructions, if any.
    pub instructions: Option<&'a str>,
}

/// Builds the system prompt from the agent's definition and its tools.
pub fn system_prompt(agent: &AgentSpec<'_>, tools: &[ToolSpec], budget_usd: f64) -> String {
    let mut prompt = format!(
        "You are {name}, a long-lived agent run by Habitat AI.\n\n\
         ## Goal\n{objective}\n\n\
         ## Done when\n{done_when}\n\n\
         ## How you work\n\
         - Work step by step with your tools. Every tool call is recorded; if your machine stops, \
         you continue later from where you were.\n\
         - Your workspace is a private folder. File paths are relative to it.\n\
         - Your budget is ${budget_usd:.2} for model use. Be efficient.\n\
         - When the done condition is met, call `finish` with a summary of how it was met. \
         Do not call it before.\n\n\
         ## Tools\n",
        name = agent.name,
        objective = agent.objective,
        done_when = agent.done_when,
    );
    for tool in tools {
        prompt.push_str(&format!("- `{}`: {}\n", tool.name, tool.description));
    }
    if let Some(instructions) = agent.instructions.filter(|i| !i.trim().is_empty()) {
        prompt.push_str("\n## Instructions from your owner\n");
        prompt.push_str(instructions.trim());
        prompt.push('\n');
    }
    prompt
}

/// The first message of the conversation.
const KICKOFF: &str = "Start working on your goal now.";

/// Sent when the model answers without calling a tool.
const NUDGE: &str = "Continue working on your goal with your tools. \
                     If the done condition is met, call `finish`.";

/// Runs the loop until the agent finishes, hits the step limit, or fails.
pub fn run(
    runner: &mut Runner,
    mind: &dyn Mind,
    agent: &AgentSpec<'_>,
    tools: &[Box<dyn Tool>],
    config: &AgentConfig,
    on_event: &mut dyn FnMut(AgentEvent<'_>),
) -> Result<AgentEnd, RunError> {
    let mut specs: Vec<ToolSpec> = tools.iter().map(|t| t.spec()).collect();
    specs.extend(memory::tool_specs());
    specs.push(tools::finish_spec());
    let base_system = system_prompt(agent, &specs, runner.budget_usd());
    let mut facts = Facts::default();
    let mut messages = vec![Message::user(KICKOFF)];
    let mut step = 1;

    loop {
        if step > config.max_steps {
            return Ok(AgentEnd::StepLimit { step: step - 1 });
        }
        let system = format!("{base_system}{}", facts.prompt_section());

        // Compact: a recorded summary is replayed where it was taken; a new
        // one is taken when the conversation is too large.
        let mut cut = memory::split_point(&messages, config.keep_recent);
        let compact = match runner.recorded_purpose(step) {
            Some(purpose) => purpose == memory::COMPACT,
            None if runner.recorded_answer(step).is_some() => false,
            None => {
                cut.is_some_and(|c| memory::should_compact(&messages, c, config.compact_at_tokens))
            }
        };
        if compact && cut.is_none() && messages.len() > 1 {
            // Recorded with other settings: still replay it as a summary.
            cut = Some(1);
        }
        if let (true, Some(cut)) = (compact, cut) {
            let tokens_before = memory::estimate_tokens(&messages);
            let (outcome, answer) = match runner.recorded_answer(step) {
                Some(recorded) => {
                    let answer = recorded?;
                    let value = serde_json::to_value(&answer).expect("a response serializes");
                    (Outcome::Replayed(value), answer)
                }
                None => {
                    let request = memory::compact_request(
                        &messages[..cut],
                        &facts,
                        agent.objective,
                        config.max_tokens,
                    );
                    runner.model_step_for(
                        step,
                        mind,
                        "compact memory",
                        &request,
                        Some(memory::COMPACT),
                    )?
                }
            };
            let mut kept = vec![memory::summary_message(KICKOFF, &answer.text)];
            kept.extend_from_slice(&messages[cut..]);
            messages = kept;
            on_event(AgentEvent::Compacted {
                step,
                outcome: &outcome,
                tokens_before,
                tokens_after: memory::estimate_tokens(&messages),
                cost_usd: answer.cost_usd,
            });
            step += 1;
            continue;
        }

        // Think: replay the recorded answer if there is one, otherwise ask.
        let (outcome, answer) = match runner.recorded_answer(step) {
            Some(recorded) => {
                let answer = recorded?;
                let value = serde_json::to_value(&answer).expect("a response serializes");
                (Outcome::Replayed(value), answer)
            }
            None => {
                let request = ModelRequest {
                    system: Some(system),
                    messages: messages.clone(),
                    tools: specs.clone(),
                    max_tokens: config.max_tokens,
                };
                runner.model_step(step, mind, "think", &request)?
            }
        };
        on_event(AgentEvent::Thought {
            step,
            outcome: &outcome,
            answer: &answer,
        });
        messages.push(assistant_message(&answer));
        step += 1;

        if answer.tool_calls.is_empty() {
            messages.push(Message::user(NUDGE));
            continue;
        }

        // Act: one step per tool call, in order.
        let mut results = Vec::new();
        let mut finished = None;
        for call in &answer.tool_calls {
            let description = describe(call);
            let outcome = if call.name == FINISH {
                let summary = call.input["summary"]
                    .as_str()
                    .unwrap_or("(no summary)")
                    .to_owned();
                finished = Some(summary.clone());
                runner.step(step, FINISH, Effect::Read, &description, |_| {
                    Ok(json!({"finished": true, "summary": summary}))
                })?
            } else if call.name == memory::SAVE || call.name == memory::FORGET {
                // Memory changes are decided from the input and the facts so
                // far, so replaying the log rebuilds the same facts.
                let key = call.input["key"].as_str().unwrap_or("").to_owned();
                let result = if call.name == memory::SAVE {
                    let value = call.input["value"].as_str().unwrap_or("");
                    match facts.save(&key, value) {
                        Ok(()) => json!({"saved": key, "facts": facts.len()}),
                        Err(error) => json!({"error": error}),
                    }
                } else if facts.forget(&key) {
                    json!({"forgot": key, "facts": facts.len()})
                } else {
                    json!({"error": format!("no fact named `{key}`")})
                };
                runner.step(step, &call.name, Effect::Read, &description, |_| Ok(result))?
            } else {
                let tool = tools.iter().find(|t| t.spec().name == call.name);
                let effect = tool.map_or(Effect::Read, |t| t.effect());
                runner.step(step, &call.name, effect, &description, |ctx| {
                    let result = match tool {
                        Some(tool) => tool.call(ctx, &call.input),
                        None => Err(format!("unknown tool `{}`", call.name)),
                    };
                    // A failed tool is a result the model can read, not a failed run.
                    Ok(result.unwrap_or_else(|error| json!({"error": error})))
                })?
            };
            on_event(AgentEvent::Acted {
                step,
                call,
                outcome: &outcome,
            });
            results.push(Part::ToolResult {
                tool_use_id: call.id.clone(),
                content: outcome.value().to_string(),
                is_error: outcome.value().get("error").is_some(),
            });
            step += 1;
        }
        messages.push(Message {
            role: "user".into(),
            content: results,
        });

        if let Some(summary) = finished {
            runner.retire()?;
            return Ok(AgentEnd::Finished { summary });
        }
    }
}

fn assistant_message(answer: &ModelResponse) -> Message {
    let mut content = Vec::new();
    if !answer.text.is_empty() {
        content.push(Part::Text {
            text: answer.text.clone(),
        });
    }
    for call in &answer.tool_calls {
        content.push(Part::ToolUse {
            id: call.id.clone(),
            name: call.name.clone(),
            input: call.input.clone(),
        });
    }
    if content.is_empty() {
        content.push(Part::Text {
            text: "(no answer)".into(),
        });
    }
    Message {
        role: "assistant".into(),
        content,
    }
}

/// A short description of a call, for the log.
fn describe(call: &ToolCall) -> String {
    let detail = ["url", "path", "key", "summary"]
        .iter()
        .find_map(|k| call.input.get(*k).and_then(Value::as_str))
        .unwrap_or("");
    let detail: String = detail.chars().take(80).collect();
    if detail.is_empty() {
        call.name.clone()
    } else {
        format!("{} {detail}", call.name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::StepContext;
    use habitat_core::history::History;
    use habitat_core::{Goal, LifecycleState, Limits};
    use habitat_minds::{MindError, Usage};
    use std::cell::{Cell, RefCell};
    use std::path::Path;
    use std::rc::Rc;

    /// A mind that plays a script: one answer per call.
    struct Scripted {
        answers: Vec<Vec<(&'static str, Value)>>,
        calls: Cell<usize>,
        seen: RefCell<Vec<ModelRequest>>,
        fail_at: Option<usize>,
    }

    impl Scripted {
        fn new(answers: Vec<Vec<(&'static str, Value)>>) -> Self {
            Self {
                answers,
                calls: Cell::new(0),
                seen: RefCell::new(Vec::new()),
                fail_at: None,
            }
        }
    }

    impl Mind for Scripted {
        fn spec(&self) -> &str {
            "test/scripted"
        }
        fn complete(&self, request: &ModelRequest) -> Result<ModelResponse, MindError> {
            if request.tools.is_empty() {
                // A memory summary, not a turn of the script.
                return Ok(ModelResponse {
                    text: format!(
                        "SUMMARY of {} messages",
                        request.messages[0].text().lines().count()
                    ),
                    model: "scripted".into(),
                    usage: Usage::default(),
                    cost_usd: Some(0.001),
                    tool_calls: Vec::new(),
                    stop_reason: None,
                });
            }
            let i = self.calls.get();
            self.seen.borrow_mut().push(request.clone());
            if self.fail_at == Some(i) {
                return Err(MindError::Unreachable {
                    url: "test".into(),
                    message: "connection lost".into(),
                });
            }
            self.calls.set(i + 1);
            let calls = self.answers[i]
                .iter()
                .enumerate()
                .map(|(n, (name, input))| ToolCall {
                    id: format!("c{i}_{n}"),
                    name: (*name).into(),
                    input: input.clone(),
                })
                .collect();
            Ok(ModelResponse {
                text: format!("thinking {i}"),
                model: "scripted".into(),
                usage: Usage::default(),
                cost_usd: Some(0.01),
                tool_calls: calls,
                stop_reason: None,
            })
        }
    }

    /// A tool that counts its calls.
    struct Counter(Rc<Cell<u32>>);

    impl Tool for Counter {
        fn spec(&self) -> ToolSpec {
            ToolSpec {
                name: "count".into(),
                description: "Counts.".into(),
                input_schema: json!({"type": "object"}),
            }
        }
        fn effect(&self) -> Effect {
            Effect::External
        }
        fn call(&self, _: &StepContext, _: &Value) -> Result<Value, String> {
            self.0.set(self.0.get() + 1);
            // Some bulk, like a real tool result, so memory fills up.
            Ok(json!({"count": self.0.get(), "log": "tick ".repeat(60)}))
        }
    }

    fn agent(root: &Path) -> History {
        History::create(
            root,
            "worker",
            Goal {
                objective: "Count twice".into(),
                done_when: "Counted twice".into(),
            },
            Limits {
                budget_usd: 1.0,
                ttl_days: 1,
            },
        )
        .unwrap()
    }

    fn spec() -> AgentSpec<'static> {
        AgentSpec {
            name: "worker",
            objective: "Count twice",
            done_when: "Counted twice",
            instructions: Some("Use the count tool."),
        }
    }

    fn script() -> Vec<Vec<(&'static str, Value)>> {
        vec![
            vec![("count", json!({}))],
            vec![("count", json!({})), ("nope", json!({}))],
            vec![(FINISH, json!({"summary": "counted twice"}))],
        ]
    }

    #[test]
    fn the_loop_runs_tools_until_finish_and_retires_the_agent() {
        let root = tempfile::tempdir().unwrap();
        let mut runner = Runner::new(agent(root.path())).unwrap();
        let mind = Scripted::new(script());
        let tools: Vec<Box<dyn Tool>> = vec![Box::new(Counter(Rc::default()))];
        let end = run(
            &mut runner,
            &mind,
            &spec(),
            &tools,
            &AgentConfig::default(),
            &mut |_| {},
        )
        .unwrap();
        assert_eq!(
            end,
            AgentEnd::Finished {
                summary: "counted twice".into()
            }
        );
        assert_eq!(mind.calls.get(), 3);

        // The second request carries the first tool result back to the model.
        let seen = mind.seen.borrow();
        let second = &seen[1];
        assert!(
            second
                .system
                .as_deref()
                .unwrap()
                .contains("Use the count tool.")
        );
        assert_eq!(second.messages.len(), 3);
        assert!(matches!(
            &second.messages[2].content[0],
            Part::ToolResult { content, .. } if content.contains("\"count\":1")
        ));
        // An unknown tool is an error result the model sees, not a crash.
        let third = &seen[2];
        assert!(matches!(
            &third.messages[4].content[1],
            Part::ToolResult { is_error: true, .. }
        ));

        let manifest = runner.history().manifest().unwrap();
        assert_eq!(manifest.state, LifecycleState::Retired);
    }

    #[test]
    fn a_crash_mid_run_resumes_without_repeating_model_calls_or_tools() {
        let root = tempfile::tempdir().unwrap();
        let count = Rc::new(Cell::new(0));
        let tools: Vec<Box<dyn Tool>> = vec![Box::new(Counter(count.clone()))];

        // First body: the second model call fails (the machine "dies").
        let mut mind = Scripted::new(script());
        mind.fail_at = Some(1);
        let mut runner = Runner::new(agent(root.path())).unwrap();
        let err = run(
            &mut runner,
            &mind,
            &spec(),
            &tools,
            &AgentConfig::default(),
            &mut |_| {},
        );
        assert!(matches!(err, Err(RunError::Mind { step: 3, .. })));
        assert_eq!(mind.calls.get(), 1);

        // New body, new mind: steps 1-2 replay, the run continues at step 3.
        let rest = Scripted {
            answers: script(),
            calls: Cell::new(1),
            seen: RefCell::new(Vec::new()),
            fail_at: None,
        };
        let mut runner = Runner::new(History::open(root.path(), "worker").unwrap()).unwrap();
        let mut replayed = 0;
        let end = run(
            &mut runner,
            &rest,
            &spec(),
            &tools,
            &AgentConfig::default(),
            &mut |e| {
                let (AgentEvent::Thought { outcome, .. }
                | AgentEvent::Acted { outcome, .. }
                | AgentEvent::Compacted { outcome, .. }) = e;
                if outcome.was_replayed() {
                    replayed += 1;
                }
            },
        )
        .unwrap();
        assert!(matches!(end, AgentEnd::Finished { .. }));
        assert_eq!(
            replayed, 2,
            "step 1 (think) and step 2 (count) were replayed"
        );
        assert_eq!(
            rest.calls.get(),
            3,
            "only the two missing answers were asked for"
        );
        // The tool ran once before the crash and once after: never repeated.
        assert_eq!(count.get(), 2);
        // The resumed request is identical to what the first body would have sent.
        let resumed = &rest.seen.borrow()[0];
        assert_eq!(resumed.messages.len(), 3);
    }

    #[test]
    fn the_step_limit_stops_the_loop() {
        let root = tempfile::tempdir().unwrap();
        let mut runner = Runner::new(agent(root.path())).unwrap();
        let mind = Scripted::new(script());
        let tools: Vec<Box<dyn Tool>> = vec![Box::new(Counter(Rc::default()))];
        let config = AgentConfig {
            max_steps: 2,
            ..AgentConfig::default()
        };
        let end = run(&mut runner, &mind, &spec(), &tools, &config, &mut |_| {}).unwrap();
        assert_eq!(end, AgentEnd::StepLimit { step: 2 });
        assert_eq!(
            runner.history().manifest().unwrap().state,
            LifecycleState::Working
        );
    }

    fn memory_script() -> Vec<Vec<(&'static str, Value)>> {
        vec![
            vec![("count", json!({}))],
            vec![(
                memory::SAVE,
                json!({"key": "first", "value": "counted once"}),
            )],
            vec![("count", json!({}))],
            vec![("count", json!({}))],
            vec![(FINISH, json!({"summary": "done"}))],
        ]
    }

    fn small_memory() -> AgentConfig {
        AgentConfig {
            compact_at_tokens: 150,
            keep_recent: 2,
            ..AgentConfig::default()
        }
    }

    #[test]
    fn long_conversations_are_summarized_and_facts_survive() {
        let root = tempfile::tempdir().unwrap();
        let mut runner = Runner::new(agent(root.path())).unwrap();
        let mind = Scripted::new(memory_script());
        let tools: Vec<Box<dyn Tool>> = vec![Box::new(Counter(Rc::default()))];
        let mut compactions = 0;
        let end = run(
            &mut runner,
            &mind,
            &spec(),
            &tools,
            &small_memory(),
            &mut |e| {
                if let AgentEvent::Compacted {
                    tokens_before,
                    tokens_after,
                    ..
                } = e
                {
                    assert!(tokens_after < tokens_before);
                    compactions += 1;
                }
            },
        )
        .unwrap();
        assert!(matches!(end, AgentEnd::Finished { .. }));
        assert!(compactions >= 1, "the conversation was summarized");

        let seen = mind.seen.borrow();
        let last = seen.last().unwrap();
        assert!(
            last.messages[0]
                .text()
                .contains("Summary of your work so far")
        );
        assert!(
            last.messages.len() < 2 * seen.len(),
            "old turns were dropped"
        );
        assert!(
            last.system
                .as_deref()
                .unwrap()
                .contains("**first**: counted once"),
            "facts stay in the prompt after a summary"
        );

        let recall = memory::recall(&runner.history().records().unwrap());
        assert_eq!(recall.facts.len(), 1);
        assert!(recall.summary.unwrap().1.starts_with("SUMMARY"));
    }

    #[test]
    fn a_resumed_agent_rebuilds_the_same_memory() {
        let root = tempfile::tempdir().unwrap();
        let tools: Vec<Box<dyn Tool>> = vec![Box::new(Counter(Rc::default()))];

        // Reference: an uninterrupted run, with its own counter.
        let reference = tempfile::tempdir().unwrap();
        let reference_tools: Vec<Box<dyn Tool>> = vec![Box::new(Counter(Rc::default()))];
        let full = Scripted::new(memory_script());
        let mut runner = Runner::new(agent(reference.path())).unwrap();
        run(
            &mut runner,
            &full,
            &spec(),
            &reference_tools,
            &small_memory(),
            &mut |_| {},
        )
        .unwrap();

        // Same script, but the machine dies before the fourth turn.
        let mut first = Scripted::new(memory_script());
        first.fail_at = Some(3);
        let mut runner = Runner::new(agent(root.path())).unwrap();
        assert!(
            run(
                &mut runner,
                &first,
                &spec(),
                &tools,
                &small_memory(),
                &mut |_| {}
            )
            .is_err()
        );

        // A summary was taken before the crash, so the resume must replay it.
        let before = History::open(root.path(), "worker")
            .unwrap()
            .records()
            .unwrap();
        assert!(memory::recall(&before).summary.is_some());

        let rest = Scripted {
            answers: memory_script(),
            calls: Cell::new(3),
            seen: RefCell::new(Vec::new()),
            fail_at: None,
        };
        let mut runner = Runner::new(History::open(root.path(), "worker").unwrap()).unwrap();
        run(
            &mut runner,
            &rest,
            &spec(),
            &tools,
            &small_memory(),
            &mut |_| {},
        )
        .unwrap();

        // The resumed body sent exactly what the uninterrupted one sent.
        let resumed = rest.seen.borrow();
        let expected = full.seen.borrow();
        assert_eq!(resumed[0], expected[3]);
        assert_eq!(resumed[1], expected[4]);
        assert!(
            resumed[0].messages[0]
                .text()
                .contains("Summary of your work so far")
        );
    }
}
