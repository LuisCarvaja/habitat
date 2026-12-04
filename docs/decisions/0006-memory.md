# 0006: Memory

- Status: Proposed
- Date: 2026-12-04

## Context

The agent loop sends the whole conversation on every step. Cost grows with
every step and long runs eventually exceed the model's context. Whatever
replaces the full conversation must still move with the agent and be rebuilt
exactly after a crash.

## Decision

1. **Summaries written by the agent's own mind.** When the conversation
   passes a threshold, older messages are replaced by a summary the mind
   writes. The newest messages that fit in half the threshold stay intact
   (at least the latest turn), and the cut never separates a tool call from
   its result.
2. **A summary is a recorded step** (`model_call` with `"purpose":
   "compact"`). On resume it is replayed at the same step, so the rebuilt
   conversation is identical.
3. **Facts saved on purpose** with `memory.save` and `memory.forget`, kept in
   every prompt and rebuilt from the log.
4. **No external store.** No vector database and no separate memory file: the
   log is the only source of truth.

## Alternatives

- **Drop old messages without a summary.** Free, but the agent forgets what
  it found and repeats work.
- **A vector store with retrieval.** Useful for agents with very long lives,
  but it adds a component that must be synced, versioned and moved. We can add
  it later as an index rebuilt from the log, like the SQLite index in 0002.
- **Summarize with a cheaper, fixed model.** Saves money, but a second model
  to configure and pay for. Agents can already switch minds; we may add a
  separate summary mind later.

## Consequences

- Long runs cost roughly the same per step instead of growing.
- A summary can lose details; facts are the way for an agent to keep what
  matters exactly.
- The threshold is a run setting: changing it does not change past steps,
  because recorded summaries are replayed where they were taken.
- The threshold follows the model's context window (a quarter of it, between
  8k and 128k tokens) when it is known, because summarizing too early loses
  details and defeats prompt caching.
