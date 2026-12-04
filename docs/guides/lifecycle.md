# Lifecycle

## Watch and steer

| Command | Use |
| --- | --- |
| `habitat list` | All agents, their state and wake time |
| `habitat status NAME` | Goal, state, mind, definition, grants, spend |
| `habitat log NAME` | Every step; `--json` for raw entries |
| `habitat memory NAME` | Facts it saved and its latest summary |

Stop a run with Ctrl+C at any time; `habitat run NAME` continues it.

## Sleep

```bash
habitat sleep NAME --until 2h --reason "waiting for the build"
habitat wake NAME
```

`--until` takes a duration (`30m`, `2h`, `3d`, `1w`), a date or an RFC 3339
time. The agent can also sleep itself with its `sleep` tool. `run` refuses
to start a sleeping agent before its wake time and wakes it after.

!!! note
    Sleeping agents do not wake by themselves yet: run them after their wake
    time.

## A new goal

```bash
habitat mutate NAME --goal "..." --done "..." --add-budget 2
habitat mutate NAME --from next.md     # new goal and prompt together
```

The agent starts a new chapter: its memory, facts and files stay, and its
next conversation starts from what it left. A retired agent comes back to
work.

## Retirement and legacy

An agent retires when it calls `finish` (its goal is met) or when you retire
it:

```bash
habitat retire NAME --reason "No longer needed"
```

It leaves `legacy.md` in its folder: its goal, how it ended, what it spent,
what it remembered and the files it produced. Its grants are dropped.

Details: [Lifecycle architecture](../architecture/lifecycle.md).
