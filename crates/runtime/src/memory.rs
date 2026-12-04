//! An agent's memory, in two layers:
//!
//! - **Working memory** is the conversation sent to the model. When it grows
//!   past a threshold, the oldest part is replaced by a summary written by the
//!   mind itself (a `compact` model step). Recent turns stay as they are.
//! - **Facts** are short notes the agent saves on purpose with `memory.save`
//!   (a price, a decision, where a file is). They are shown in every prompt
//!   and survive compaction.
//!
//! Both are rebuilt from the log, so memory travels with the agent.
//!
//! See `docs/architecture/memory.md`.

use habitat_core::LogEntry;
use habitat_core::history::Record;
use habitat_minds::{Message, ModelRequest, Part, ToolSpec};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};

/// Tool that saves a fact.
pub const SAVE: &str = "memory.save";
/// Tool that forgets a fact.
pub const FORGET: &str = "memory.forget";
/// Purpose recorded on model steps that summarize the working memory.
pub const COMPACT: &str = "compact";

/// Most facts an agent may keep.
pub const MAX_FACTS: usize = 100;
/// Longest fact, in characters.
pub const MAX_FACT_CHARS: usize = 1_000;

/// Facts the agent chose to remember, by key.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Facts(BTreeMap<String, String>);

impl Facts {
    /// Saves or replaces a fact. Returns an error message if it does not fit.
    pub fn save(&mut self, key: &str, value: &str) -> Result<(), String> {
        let key = key.trim();
        if key.is_empty() {
            return Err("`key` must not be empty".into());
        }
        if value.chars().count() > MAX_FACT_CHARS {
            return Err(format!(
                "a fact can have at most {MAX_FACT_CHARS} characters"
            ));
        }
        if !self.0.contains_key(key) && self.0.len() >= MAX_FACTS {
            return Err(format!(
                "memory is full ({MAX_FACTS} facts); forget one first"
            ));
        }
        self.0.insert(key.to_owned(), value.to_owned());
        Ok(())
    }

    /// Forgets a fact. Returns false if there was none with that key.
    pub fn forget(&mut self, key: &str) -> bool {
        self.0.remove(key.trim()).is_some()
    }

    /// The facts, sorted by key.
    pub fn iter(&self) -> impl Iterator<Item = (&String, &String)> {
        self.0.iter()
    }

    /// Number of facts.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// True if there are no facts.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The facts as a prompt section, or an empty string.
    pub fn prompt_section(&self) -> String {
        if self.0.is_empty() {
            return String::new();
        }
        let mut out = String::from("\n## What you remember\n");
        for (key, value) in &self.0 {
            out.push_str(&format!("- **{key}**: {value}\n"));
        }
        out
    }
}

/// `memory.save` and `memory.forget`, as shown to the model.
pub fn tool_specs() -> Vec<ToolSpec> {
    vec![
        ToolSpec {
            name: SAVE.into(),
            description:
                "Remember an important fact for the rest of your life: a value you found, \
                          a decision, where something is. Facts stay in your prompt even when \
                          older conversation is summarized. Saving an existing key replaces it."
                    .into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "key": {"type": "string", "description": "Short name, for example `acme_price`."},
                    "value": {"type": "string", "description": "The fact, in at most 1000 characters."}
                },
                "required": ["key", "value"]
            }),
        },
        ToolSpec {
            name: FORGET.into(),
            description: "Forget a fact you no longer need.".into(),
            input_schema: json!({
                "type": "object",
                "properties": {"key": {"type": "string"}},
                "required": ["key"]
            }),
        },
    ]
}

/// The memory threshold for a model with `context` tokens: a quarter of it,
/// between 8,000 and 128,000. Large windows are used without summarizing
/// often (which would also defeat providers' prompt caching); small ones keep
/// room for the answer and the tools.
pub fn threshold_for(context: u64) -> u64 {
    (context / 4).clamp(8_000, 128_000)
}

/// Rough size of a conversation in tokens (about 4 characters per token).
/// The system prompt is left out: summarizing cannot make it smaller.
pub fn estimate_tokens(messages: &[Message]) -> u64 {
    let chars: usize = messages
        .iter()
        .flat_map(|m| &m.content)
        .map(|part| match part {
            Part::Text { text } => text.len(),
            Part::ToolUse { name, input, .. } => name.len() + input.to_string().len(),
            Part::ToolResult { content, .. } => content.len(),
            Part::Reasoning { text, details } => {
                text.len() + details.as_ref().map_or(0, |d| d.to_string().len())
            }
        })
        .sum::<usize>();
    (chars / 4) as u64
}

/// Where to cut the conversation: messages before the returned index are
/// summarized, the rest is kept. The kept part starts with an assistant
/// message, so tool calls and their results stay together. It holds at least
/// `min_keep` messages, and as many more recent messages as fit in
/// `tail_budget` tokens, so that after a summary the conversation is well
/// under the threshold and the agent does not summarize again right away.
/// `None` if there is nothing to summarize.
pub fn split_point(messages: &[Message], min_keep: usize, tail_budget: u64) -> Option<usize> {
    let latest = messages.len().checked_sub(min_keep.max(1))?;
    let candidates: Vec<usize> = (2..=latest)
        .filter(|&i| messages[i].role == "assistant")
        .collect();
    // The earliest cut whose kept part fits; otherwise the latest cut.
    candidates
        .iter()
        .copied()
        .find(|&i| estimate_tokens(&messages[i..]) <= tail_budget)
        .or_else(|| candidates.last().copied())
}

/// Whether to summarize now: the conversation passed `threshold` tokens and
/// the part that would be summarized is at least a quarter of it, so the
/// summary is worth its cost and the agent does not summarize every step.
pub fn should_compact(messages: &[Message], cut: usize, threshold: u64) -> bool {
    estimate_tokens(messages) > threshold && estimate_tokens(&messages[..cut]) > threshold / 4
}

/// The request that asks the mind to summarize `old` messages.
pub fn compact_request(
    old: &[Message],
    facts: &Facts,
    goal: &str,
    max_tokens: u32,
) -> ModelRequest {
    let mut transcript = String::new();
    for message in old {
        for part in &message.content {
            let line = match part {
                Part::Text { text } => format!("[{}] {}", message.role, text),
                Part::ToolUse { name, input, .. } => format!("[tool call] {name} {input}"),
                // Reasoning is how the agent thought, not what it found.
                Part::Reasoning { .. } => continue,
                Part::ToolResult {
                    content, is_error, ..
                } => {
                    let label = if *is_error {
                        "tool error"
                    } else {
                        "tool result"
                    };
                    format!("[{label}] {}", clip(content, 2_000))
                }
            };
            transcript.push_str(&line);
            transcript.push('\n');
        }
    }
    let facts_note = if facts.is_empty() {
        String::new()
    } else {
        format!(
            "\nThe agent already keeps these facts, so you do not need to repeat them:{}",
            facts.prompt_section()
        )
    };
    ModelRequest {
        system: Some(
            "You maintain the working memory of a long-lived AI agent. Summarize the transcript \
             you are given so the agent can continue without it."
                .into(),
        ),
        messages: vec![Message::user(format!(
            "The agent's goal: {goal}\n{facts_note}\n\
             Write a summary of the work so far, in the agent's first person, with:\n\
             1. What has been done, step by step, briefly.\n\
             2. Every finding with its exact values (numbers, names, URLs, file paths).\n\
             3. What failed and should not be retried.\n\
             4. What is left to do.\n\
             Be complete about values and brief about everything else.\n\n\
             ## Transcript\n{transcript}"
        ))],
        tools: Vec::new(),
        max_tokens,
    }
}

/// The new start of the conversation after a compaction.
pub fn summary_message(kickoff: &str, summary: &str) -> Message {
    Message::user(format!(
        "{kickoff}\n\n## Summary of your work so far\n(Older steps were summarized to save memory.)\n{summary}"
    ))
}

/// What an agent remembers, read from its log without running it.
#[derive(Debug, Default)]
pub struct Recall {
    /// Facts saved with `memory.save` and not forgotten.
    pub facts: Facts,
    /// The latest summary: its step and text.
    pub summary: Option<(u64, String)>,
}

/// Rebuilds facts and the latest summary from a log.
///
/// Tool steps follow the model step that asked for them, in order, so the
/// input of each memory call is found in the preceding answer.
pub fn recall(records: &[Record]) -> Recall {
    let mut recall = Recall::default();
    let mut inputs: HashMap<u64, Value> = HashMap::new();
    for record in records {
        match &record.entry {
            LogEntry::ModelCall {
                step,
                response,
                purpose,
                ..
            } => {
                if purpose.as_deref() == Some(COMPACT) {
                    let text = response["text"].as_str().unwrap_or("").to_owned();
                    recall.summary = Some((*step, text));
                }
                for (i, call) in response["tool_calls"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .enumerate()
                {
                    inputs.insert(step + 1 + i as u64, call["input"].clone());
                }
            }
            LogEntry::ToolCall {
                step, tool, result, ..
            } if result.get("error").is_none() => {
                let input = inputs.get(step).cloned().unwrap_or_default();
                let key = input["key"].as_str().unwrap_or("");
                if tool == SAVE {
                    let _ = recall
                        .facts
                        .save(key, input["value"].as_str().unwrap_or(""));
                } else if tool == FORGET {
                    recall.facts.forget(key);
                }
            }
            _ => {}
        }
    }
    recall
}

fn clip(text: &str, max: usize) -> String {
    if text.chars().count() > max {
        format!("{}...", text.chars().take(max).collect::<String>())
    } else {
        text.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turn(i: usize) -> Vec<Message> {
        vec![
            Message {
                role: "assistant".into(),
                content: vec![Part::ToolUse {
                    id: format!("t{i}"),
                    name: "web.fetch".into(),
                    input: json!({"url": "https://example.com"}),
                }],
            },
            Message {
                role: "user".into(),
                content: vec![Part::ToolResult {
                    tool_use_id: format!("t{i}"),
                    content: "x".repeat(400),
                    is_error: false,
                }],
            },
        ]
    }

    #[test]
    fn the_cut_keeps_tool_calls_with_their_results() {
        let mut messages = vec![Message::user("start")];
        for i in 0..5 {
            messages.extend(turn(i));
        }
        // 11 messages: user, then 5 x (assistant, user), about 110 tokens per turn.
        let cut = split_point(&messages, 2, 0).unwrap();
        assert_eq!(cut, 9, "nothing fits the budget: keep only the last turn");
        let cut = split_point(&messages, 2, 250).unwrap();
        assert_eq!(cut, 7, "two turns fit in 250 tokens");
        assert_eq!(messages[cut].role, "assistant");
        let cut = split_point(&messages, 2, 10_000).unwrap();
        assert_eq!(
            cut, 3,
            "everything fits: still summarize at least the first turn"
        );
        assert_eq!(
            split_point(&messages[..3], 2, 0),
            None,
            "too little to summarize"
        );
    }

    #[test]
    fn the_threshold_follows_the_model() {
        assert_eq!(threshold_for(1_048_576), 128_000);
        assert_eq!(threshold_for(200_000), 50_000);
        assert_eq!(threshold_for(8_192), 8_000);
    }

    #[test]
    fn facts_have_limits_and_show_in_the_prompt() {
        let mut facts = Facts::default();
        facts.save("acme_price", "$107").unwrap();
        facts.save("acme_price", "$108").unwrap();
        assert_eq!(facts.len(), 1);
        assert!(facts.prompt_section().contains("**acme_price**: $108"));
        assert!(facts.save(" ", "x").is_err());
        assert!(facts.save("big", &"x".repeat(MAX_FACT_CHARS + 1)).is_err());
        for i in 0..MAX_FACTS - 1 {
            facts.save(&format!("k{i}"), "v").unwrap();
        }
        assert!(facts.save("one_more", "v").is_err());
        assert!(facts.forget("k0"));
        assert!(!facts.forget("k0"));
        facts.save("one_more", "v").unwrap();
    }

    #[test]
    fn the_compact_request_carries_values_and_skips_known_facts() {
        let mut facts = Facts::default();
        facts.save("acme_price", "$107").unwrap();
        let mut old = vec![Message::user("start")];
        old.extend(turn(0));
        let request = compact_request(&old, &facts, "Track prices", 1000);
        let text = request.messages[0].text();
        assert!(text.contains("Track prices"));
        assert!(text.contains("[tool call] web.fetch"));
        assert!(text.contains("acme_price"));
        assert!(request.tools.is_empty());
    }
}
