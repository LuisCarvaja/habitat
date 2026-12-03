//! The runtime runs an agent's steps and resumes it from its log.
//!
//! Every step follows the same rule: **write the intent, act, write the
//! result.** Because of that rule, a body that dies at any moment leaves a log
//! from which a new body can continue:
//!
//! - a step with a recorded result is **replayed**: the result is read from
//!   the log and the action is not repeated (no second model call, no second
//!   email);
//! - a step with an intent but no result was interrupted. A read-only or model
//!   step simply runs again. An external step runs again with
//!   [`StepContext::resumed`] set, and must use its idempotency key to check
//!   whether the effect already happened before repeating it.
//!
//! See `docs/architecture/runner.md`.

use habitat_core::history::{History, Record};
use habitat_core::{CoreError, LifecycleState, LogEntry};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

/// What kind of action a step performs. It decides how the step is resumed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    /// Reads something and changes nothing outside the agent (fetch a page, read a file).
    Read,
    /// Calls a model. Recorded so that a resumed agent never pays for the same answer twice.
    Model,
    /// Changes something outside the agent (send an email, pay, open a pull request).
    External,
}

/// What the runner did with a step.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    /// The action ran now and its result was recorded.
    Executed(Value),
    /// The result was read from the log; the action did not run again.
    Replayed(Value),
}

impl Outcome {
    /// The step's result, wherever it came from.
    pub fn value(&self) -> &Value {
        match self {
            Outcome::Executed(v) | Outcome::Replayed(v) => v,
        }
    }

    /// True if the result came from the log.
    pub fn was_replayed(&self) -> bool {
        matches!(self, Outcome::Replayed(_))
    }
}

/// Information passed to the code that performs a step.
#[derive(Debug, Clone)]
pub struct StepContext {
    /// Step number.
    pub step: u64,
    /// Stable key for this step. External tools must use it so that the same
    /// effect is never applied twice.
    pub idempotency_key: String,
    /// True if this step was started before and interrupted. An external tool
    /// must check, using the idempotency key, whether its effect already happened.
    pub resumed: bool,
}

/// Errors from running steps.
#[derive(Debug, thiserror::Error)]
pub enum RunError {
    /// The history could not be read or written.
    #[error(transparent)]
    Core(#[from] CoreError),
    /// The step's action returned an error. Its intent stays in the log, so
    /// running again retries it.
    #[error("step {step} failed: {message}")]
    StepFailed {
        /// Step number.
        step: u64,
        /// Error reported by the action.
        message: String,
    },
    /// The agent asked for a different action than the one recorded for this
    /// step. Replaying would give it a result that does not match.
    #[error(
        "step {step} diverged: the log recorded `{recorded}` but the agent asked for `{requested}`"
    )]
    Divergence {
        /// Step number.
        step: u64,
        /// Tool or model recorded in the log.
        recorded: String,
        /// Tool or model requested now.
        requested: String,
    },
}

#[derive(Debug)]
struct Committed {
    tool: String,
    result: Value,
}

/// Runs steps for one agent, recording each in its history.
#[derive(Debug)]
pub struct Runner {
    history: History,
    agent_id: String,
    committed: HashMap<u64, Committed>,
    pending: HashSet<u64>,
}

impl Runner {
    /// Prepares an agent to run: indexes its log and marks it as working.
    pub fn new(mut history: History) -> Result<Self, RunError> {
        let manifest = history.manifest()?;
        if manifest.state == LifecycleState::Retired {
            return Err(RunError::StepFailed {
                step: 0,
                message: format!("agent `{}` is retired", manifest.name),
            });
        }
        let (committed, pending) = index(&history.records()?);
        if manifest.state != LifecycleState::Working {
            history.set_state(LifecycleState::Working)?;
        }
        Ok(Self {
            history,
            agent_id: manifest.agent_id.0,
            committed,
            pending,
        })
    }

    /// The highest step with a recorded result, if any.
    pub fn last_committed_step(&self) -> Option<u64> {
        self.committed.keys().copied().max()
    }

    /// The history this runner writes to.
    pub fn history(&self) -> &History {
        &self.history
    }

    /// Runs one step, or replays it if its result is already in the log.
    ///
    /// `tool` names the tool or model; `run` performs the action and returns
    /// its result as JSON.
    pub fn step<F>(
        &mut self,
        step: u64,
        tool: &str,
        effect: Effect,
        description: &str,
        run: F,
    ) -> Result<Outcome, RunError>
    where
        F: FnOnce(&StepContext) -> Result<Value, String>,
    {
        if let Some(done) = self.committed.get(&step) {
            if done.tool != tool {
                return Err(RunError::Divergence {
                    step,
                    recorded: done.tool.clone(),
                    requested: tool.to_owned(),
                });
            }
            return Ok(Outcome::Replayed(done.result.clone()));
        }

        let resumed = self.pending.contains(&step);
        if !resumed {
            self.history.append(LogEntry::StepIntent {
                step,
                description: description.to_owned(),
            })?;
            self.pending.insert(step);
        }

        let ctx = StepContext {
            step,
            idempotency_key: format!("{}:{step}:{tool}", self.agent_id),
            resumed,
        };
        let result = run(&ctx).map_err(|message| RunError::StepFailed { step, message })?;

        let entry = match effect {
            Effect::Model => LogEntry::ModelCall {
                step,
                mind: tool.to_owned(),
                request_digest: String::new(),
                response: result.clone(),
            },
            Effect::Read | Effect::External => LogEntry::ToolCall {
                step,
                tool: tool.to_owned(),
                idempotency_key: ctx.idempotency_key,
                result: result.clone(),
            },
        };
        self.history.append(entry)?;
        self.pending.remove(&step);
        self.committed.insert(
            step,
            Committed {
                tool: tool.to_owned(),
                result: result.clone(),
            },
        );
        Ok(Outcome::Executed(result))
    }
}

/// Builds the replay index: committed results per step, and steps that were
/// started but not finished.
fn index(records: &[Record]) -> (HashMap<u64, Committed>, HashSet<u64>) {
    let mut committed = HashMap::new();
    let mut pending = HashSet::new();
    for record in records {
        match &record.entry {
            LogEntry::StepIntent { step, .. } => {
                pending.insert(*step);
            }
            LogEntry::ToolCall {
                step, tool, result, ..
            } => {
                pending.remove(step);
                committed.insert(
                    *step,
                    Committed {
                        tool: tool.clone(),
                        result: result.clone(),
                    },
                );
            }
            LogEntry::ModelCall {
                step,
                mind,
                response,
                ..
            } => {
                pending.remove(step);
                committed.insert(
                    *step,
                    Committed {
                        tool: mind.clone(),
                        result: response.clone(),
                    },
                );
            }
            _ => {}
        }
    }
    (committed, pending)
}

/// Returns the number of the last step that has a recorded result, if any.
pub fn last_committed_step(log: &[LogEntry]) -> Option<u64> {
    log.iter()
        .filter_map(|entry| match entry {
            LogEntry::ModelCall { step, .. } | LogEntry::ToolCall { step, .. } => Some(*step),
            _ => None,
        })
        .max()
}

#[cfg(test)]
mod tests {
    use super::*;
    use habitat_core::{Goal, Limits};
    use serde_json::json;
    use std::cell::Cell;
    use std::path::Path;

    fn new_agent(root: &Path) -> History {
        History::create(
            root,
            "tester",
            Goal {
                objective: "test".into(),
                done_when: "tests pass".into(),
            },
            Limits {
                budget_usd: 1.0,
                ttl_days: 1,
            },
        )
        .unwrap()
    }

    fn reopen(root: &Path) -> Runner {
        Runner::new(History::open(root, "tester").unwrap()).unwrap()
    }

    #[test]
    fn executed_steps_are_replayed_after_restart() {
        let root = tempfile::tempdir().unwrap();
        let mut runner = Runner::new(new_agent(root.path())).unwrap();
        let first = runner
            .step(1, "web.fetch", Effect::Read, "fetch", |_| Ok(json!(42)))
            .unwrap();
        assert_eq!(first, Outcome::Executed(json!(42)));

        let calls = Cell::new(0);
        let mut runner = reopen(root.path());
        let again = runner
            .step(1, "web.fetch", Effect::Read, "fetch", |_| {
                calls.set(calls.get() + 1);
                Ok(json!(0))
            })
            .unwrap();
        assert_eq!(again, Outcome::Replayed(json!(42)));
        assert_eq!(calls.get(), 0, "a committed step must not run again");
    }

    #[test]
    fn model_answers_are_recorded_and_not_paid_twice() {
        let root = tempfile::tempdir().unwrap();
        let mut runner = Runner::new(new_agent(root.path())).unwrap();
        runner
            .step(1, "anthropic/claude", Effect::Model, "plan", |_| {
                Ok(json!("plan A"))
            })
            .unwrap();

        let mut runner = reopen(root.path());
        let outcome = runner
            .step(1, "anthropic/claude", Effect::Model, "plan", |_| {
                Ok(json!("plan B"))
            })
            .unwrap();
        assert_eq!(outcome, Outcome::Replayed(json!("plan A")));
    }

    #[test]
    fn an_interrupted_external_step_is_resumed_with_its_key() {
        let root = tempfile::tempdir().unwrap();
        let mut runner = Runner::new(new_agent(root.path())).unwrap();
        let failed = runner.step(1, "email.send", Effect::External, "send", |_| {
            Err("connection lost".into())
        });
        assert!(matches!(failed, Err(RunError::StepFailed { step: 1, .. })));

        let mut runner = reopen(root.path());
        let seen = std::cell::RefCell::new(None);
        runner
            .step(1, "email.send", Effect::External, "send", |ctx| {
                *seen.borrow_mut() = Some(ctx.clone());
                Ok(json!({"sent": true}))
            })
            .unwrap();
        let ctx = seen.into_inner().unwrap();
        assert!(ctx.resumed, "the tool must know it may have run before");
        assert!(ctx.idempotency_key.ends_with(":1:email.send"));
    }

    #[test]
    fn a_different_tool_for_a_recorded_step_is_a_divergence() {
        let root = tempfile::tempdir().unwrap();
        let mut runner = Runner::new(new_agent(root.path())).unwrap();
        runner
            .step(1, "web.fetch", Effect::Read, "fetch", |_| Ok(json!(1)))
            .unwrap();
        let err = runner
            .step(1, "email.send", Effect::External, "send", |_| Ok(json!(1)))
            .unwrap_err();
        assert!(matches!(err, RunError::Divergence { step: 1, .. }));
    }

    #[test]
    fn last_committed_step_follows_results_not_intents() {
        let root = tempfile::tempdir().unwrap();
        let mut runner = Runner::new(new_agent(root.path())).unwrap();
        runner
            .step(1, "a", Effect::Read, "a", |_| Ok(json!(1)))
            .unwrap();
        let _ = runner.step(2, "b", Effect::Read, "b", |_| Err("boom".into()));
        assert_eq!(runner.last_committed_step(), Some(1));
        assert_eq!(reopen(root.path()).last_committed_step(), Some(1));
    }

    #[test]
    fn running_marks_the_agent_as_working() {
        let root = tempfile::tempdir().unwrap();
        let runner = Runner::new(new_agent(root.path())).unwrap();
        assert_eq!(
            runner.history().manifest().unwrap().state,
            LifecycleState::Working
        );
    }
}
