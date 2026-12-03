//! The runtime runs an agent inside a body.
//!
//! Its central job is resuming: given the log of an agent, find the last
//! committed step so a new body can continue from there without repeating
//! model calls or external actions.

use habitat_core::LogEntry;

/// Returns the number of the last step that has a recorded result, if any.
///
/// A step counts as committed once a model call or tool call for it is in the
/// log. A `StepIntent` alone means the step started but may not have finished.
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
    use serde_json::json;

    #[test]
    fn an_intent_without_a_result_is_not_committed() {
        let log = vec![
            LogEntry::StepIntent {
                step: 1,
                description: "fetch".into(),
            },
            LogEntry::ToolCall {
                step: 1,
                tool: "browser.open".into(),
                idempotency_key: "s1".into(),
                result: json!({"status": 200}),
            },
            LogEntry::StepIntent {
                step: 2,
                description: "summarize".into(),
            },
        ];
        assert_eq!(last_committed_step(&log), Some(1));
    }
}
