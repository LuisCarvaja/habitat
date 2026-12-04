# 0008: Lifecycle

- Status: Proposed
- Date: 2026-12-04

## Context

The project promises agents that are born with a goal, work, sleep, move and
retire. The runner, memory and agent loop exist; the transitions between
states did not.

## Decision

1. **Sleep** is a state with a wake time, set by the owner (`habitat sleep`)
   or by the agent (`sleep` tool). A sleep ends the run; running after the
   wake time continues the same conversation. No scheduler yet.
2. **Mutate** gives a new goal and starts a **chapter** at the next step. The
   new conversation starts with the previous goal and what the agent left;
   facts and files carry over. Goal changes go through the owner only; the
   definition file cannot change the goal (0007).
3. **Retire** writes a legacy (`legacy.md` and a `legacy` record) from the log:
   goal, outcome, spend, minds, earlier goals, facts and files.
4. **Move** is exclusive and file-based for now: the source records the move
   and stops (`moving`), then writes a `.tar.gz` bundle; `import` restores the
   agent with the state it had. One agent never lives in two places.

## Alternatives

- **Continue the same conversation after a new goal.** Keeps more context,
  but the old goal's turns compete with the new one and grow the cost.
  Chapters keep what matters (summary and facts) and start clean.
- **Copy instead of move.** Simpler, but two copies of the same agent would
  diverge and both could act, for example send the same email twice.
- **A daemon for sleep from day one.** Needed eventually, but it is a
  separate piece (service install on three OSes); the state model comes first.

## Consequences

- An agent's whole life is readable in its log, including every goal it had
  and every machine it lived on.
- Bundles hold the full history in plain text until encryption lands.
- Without a scheduler, waking on time depends on something calling `run`.
