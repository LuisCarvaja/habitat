# 0005: The agent loop

- Status: Proposed
- Date: 2026-12-04

## Context

With minds that can call tools, agents can work on their own. The loop that
drives them has to keep the promise of the project: an agent can lose its
body at any moment and continue elsewhere, with nothing repeated and nothing
lost. It also has to say where an agent's prompt comes from.

## Decision

1. **Every answer and every tool call is a numbered step** recorded by the
   runner. The loop has no state of its own.
2. **The conversation is rebuilt from the log.** On resume, recorded answers
   and tool results are replayed in order, which recreates the exact
   conversation. Recorded answers are reused without checking the request
   digest, because the request itself is derived from the log.
3. **The prompt is the agent's definition**: goal, done condition, budget,
   tools and instructions. Instructions are versioned in the log with their
   full text; the default mind too.
4. **Tool errors are results.** The model sees `{"error": ...}` and can
   recover. Only an unreachable model or a broken log stops the run.
5. **`finish` retires the agent**, with its summary in the log. A retired
   agent does not run again.
6. **`web.fetch` allows any domain unless `--allow-domain` is given**, until
   the egress broker enforces allow-lists inside bodies.

## Alternatives

- **Keep the conversation in a separate file.** Simpler to read, but a second
  source of truth that can disagree with the log after a crash.
- **Retry failed tools automatically.** Hides problems the model could solve
  (a wrong URL, a missing file) and can repeat external effects.
- **Leave the agent working after `finish`.** Possible later for agents with
  recurring goals; for now a met goal ends the agent's life, as designed.
- **Deny all domains by default.** Safer, but unusable until the broker and
  per-agent allow-lists exist. We chose to allow and say so clearly.

## Consequences

- A crash or a model outage costs nothing already done.
- Changing instructions affects only new steps; the history shows when.
- Long runs send the whole conversation each time. Memory with compaction is
  the next step to keep cost flat.
