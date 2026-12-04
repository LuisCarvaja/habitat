# Lifecycle

An agent is born with a goal, works, can sleep, can be given a new goal, can
move to another machine, and retires leaving a legacy. Every transition is a
record in its log.
Code: [`crates/core/src/history.rs`](../../crates/core/src/history.rs),
[`crates/core/src/bundle.rs`](../../crates/core/src/bundle.rs),
[`crates/runtime/src/lifecycle.rs`](../../crates/runtime/src/lifecycle.rs).
Decision: [0008: Lifecycle](../decisions/0008-lifecycle.md).

```mermaid
stateDiagram-v2
    [*] --> born: create
    born --> working: run
    working --> sleeping: sleep (owner or agent)
    sleeping --> working: wake, or run after wake time
    working --> retired: finish, or retire
    retired --> working: mutate (new goal)
    working --> moving: move
    sleeping --> moving: move
    retired --> moving: move
    moving --> [*]: lives where it is imported
```

## Commands

| Command | What it does | Recorded |
| --- | --- | --- |
| `habitat sleep NAME --until 2h\|3d\|2026-12-05T08:00:00Z [--reason]` | Sleeps until a time | `sleep`, `state` |
| `habitat wake NAME` | Wakes it now | `state` |
| `habitat mutate NAME --from FILE` or `--goal ... --done ...` `[--add-budget USD] [--ttl-days N]` | New goal; memory and files stay | `mutated`, `state` (and `instructions`, `mind` with `--from`) |
| `habitat retire NAME [--reason ...]` | Retires it before its goal is met | `legacy`, `state` |
| `habitat move NAME --to FILE` | Moves it out to a bundle | `moved`, `state` |
| `habitat import FILE` | Moves it in on this machine | `moved`, `state` |

`run` respects the state: a sleeping agent is not run before its wake time
(`run` after that time wakes it), a retired agent shows its summary and
legacy, and a moved agent says where it went.

## Sleep

An owner can put an agent to sleep, and so can the agent itself with the
`sleep` tool (`until`, `reason`). When the agent sleeps, the run ends and no
process or machine is held. Running it after the wake time continues the
conversation exactly where it was; the agent sees its own sleep call and its
result, and today's date in its prompt.

There is no scheduler yet: something must call `habitat run` after the wake
time (cron, Task Scheduler, or by hand). A daemon that wakes agents is
planned.

## New goals: chapters

`mutate` records the new goal with the step where it starts. From that step
the agent works in a new **chapter**: a fresh conversation whose first
message names its previous goal and what it left (its `finish` summary or
legacy). Facts saved with `memory.save` carry over; files in its workspace
stay. Budget can be increased with `--add-budget`; spend keeps counting.

Changing the goal of a working agent is allowed too; its unfinished
conversation stays in the log but is not carried into the new chapter.

The agent's definition was written for its old goal. `mutate --from FILE`
changes goal, done condition, prompt and, if set in the file, budget,
lifetime and mind together; flags win over the file. Changing only the goal
of an agent that has a definition prints a warning: in a real run, an agent
whose definition still asked for `report.md` and whose new goal asked for
`report-show.md` wrote both.

## Retirement and legacy

When an agent calls `finish`, or its owner runs `retire`, Habitat writes its
**legacy**: `legacy.md` in the agent folder and the same text in a `legacy`
record. It covers the goal and done condition, the outcome, steps, model
calls, spend, minds used, earlier goals, the facts it remembered and the files
it left.

## Moving

`habitat move NAME --to agent.habitat` writes a **bundle**: a `.tar.gz` with
`bundle.json` (format, agent id, name, time) and the agent folder. Moving is
exclusive: before writing, the source records the move and switches to
`moving`, so it refuses to run, sleep or change. `habitat import` on the
other machine unpacks it, records the arrival and restores the state it had
before leaving (an agent that was sleeping keeps sleeping).

Safety: entries outside the agent folder, links and special files are
rejected. An agent can come back to a machine it left: the old `moving` copy
with the same id is replaced. Any other agent with the same name blocks the
import.

**Bundles are not encrypted yet.** They contain the full history, including
page contents and model answers. Encryption of bundles is the next step.

## Not built yet

- Encrypted bundles, and moving through S3 or SSH without a file.
- A daemon that wakes sleeping agents on time, and wake on events.
- Lifetime enforcement (`ttl_days`): today it is recorded, not enforced.
- Secrets revoked on retirement (secrets are not built yet).
