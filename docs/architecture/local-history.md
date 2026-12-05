# Local history

This document explains how an agent's history is stored on a local disk today.
Code: [`crates/core/src/history.rs`](https://github.com/habitat-ai-labs/habitat/blob/main/crates/core/src/history.rs).
Format contract: [spec/history-v0.md](../spec/history-v0.md).

## Why the history matters

In Habitat an agent **is its history**. The machine running it (the body) can
disappear at any moment; anything not written to the history is lost. So the
rule is simple: **write first, then act.**

## Where it lives

```text
~/.habitat/                      or $HABITAT_HOME, or --home DIR
  agents/
    watcher/                     one folder per agent, named after it
      agent.json                 the manifest: who the agent is, right now
      log/
        000000.jsonl             the log: everything that happened, in order
```

Two files, two roles:

| File | Role | How it changes |
| --- | --- | --- |
| `agent.json` | Current snapshot: identity, goal, limits, state | Replaced as a whole |
| `log/000000.jsonl` | Full history: every event since birth | Only grows, never edited |

If they ever disagree, **the log is the truth**: the manifest can be rebuilt
from the log, not the other way around.

## The manifest (`agent.json`)

```json
{
  "format_version": 0,
  "agent_id": "agt_01M8X6YJ6GPHVXVZ97FNVKESNG",
  "name": "watcher",
  "goal": {
    "objective": "Track prices of 40 suppliers",
    "done_when": "8 weekly reports delivered"
  },
  "limits": { "budget_usd": 30.0, "ttl_days": 90 },
  "state": "born",
  "created_at": "2026-12-03T05:45:01.392301754Z",
  "secrets": []
}
```

- `agent_id` is a [ULID](https://github.com/ulid/spec) with an `agt_` prefix. It
  is unique, sortable by creation time, and **never changes**, even when the
  agent moves or is renamed.
- `name` is what people type in commands. It is unique only within one home folder.
- `format_version` lets future versions refuse or migrate old histories.

## The log (`log/000000.jsonl`)

One JSON object per line. Each line is a **record**: a sequence number, a
timestamp and an entry.

```json
{"seq":1,"at":"2026-12-03T05:45:01.45Z","kind":"born","goal":{...},"limits":{...}}
{"seq":2,"at":"2026-12-03T05:46:10.02Z","kind":"state","state":"working"}
{"seq":3,"at":"2026-12-03T05:46:11.80Z","kind":"step_intent","step":1,"description":"open supplier site"}
```

- `seq` starts at 1 and increases by exactly one per record.
- `kind` says what happened. The kinds are listed in the spec.

## What happens on each operation

### Creating an agent (`habitat create`)

```mermaid
sequenceDiagram
    participant CLI as habitat create
    participant H as History
    participant Disk
    CLI->>H: create(name, goal, limits)
    H->>H: validate name and done condition
    H->>Disk: fail if agents/name/agent.json exists
    H->>Disk: create agents/name/log/
    H->>Disk: write agent.json (atomically)
    H->>Disk: append record 1, kind born, then fsync
    H-->>CLI: agent id and folder
```

Validation rejects:

- names outside `a-z`, `0-9`, `-`, `_` or longer than 64 characters;
- goals without an objective or without a done condition;
- a name already used in the same home folder.

### Appending to the log

1. Build the record with the next `seq` and the current time.
2. Encode it as one line of JSON.
3. Append the line to the end of the file.
4. Call `fsync`: the operating system confirms the bytes are on the disk.
5. Only then return to the caller.

Step 4 is what makes "write first, then act" real: once `append` returns, the
record survives a power cut. It costs a few milliseconds per record.

### Changing state

`set_state` first appends a `state` record to the log, then rewrites the
manifest. If the machine dies between the two, the log already has the truth
and the manifest can be corrected from it.

### Writing the manifest atomically

The manifest is written to `agent.json.tmp`, flushed to disk, then renamed over
`agent.json`. A rename replaces the file in one step, so a reader sees either
the old manifest or the new one, never half of each.

### Opening an agent and reading the log

`open` checks that the manifest exists and that its `format_version` is known,
then reads the log to find the next `seq`.

Reading tolerates exactly one kind of damage: **an incomplete last line**,
which is what a crash in the middle of an append leaves behind. That line is
ignored, because its step never committed. A bad line anywhere else means the
file was corrupted, and reading stops with an error instead of guessing.

## Commands that use it today

| Command | What it does |
| --- | --- |
| `habitat create NAME --goal ... --done ... [--budget USD] [--ttl-days N]` | Creates the folder, manifest and first record |
| `habitat list` | Lists agents and their state |
| `habitat status NAME` | Shows identity, goal, limits and number of records |
| `habitat log NAME [--json]` | Shows the log as a table, or as raw JSON lines |

## Not built yet

The runner that executes and resumes steps is described in [runner.md](runner.md).


| Piece | Planned for |
| --- | --- |
| Layered memory (`memory/`) | MVP week 2 |
| Workspace snapshots by content hash (`workspace/`, `chunks/`) | MVP week 4 |
| Encryption of the history at rest (bundles are already encrypted, see lifecycle.md) | MVP week 4 |
| Lease so only one body acts at a time (`lease.json`) | MVP week 4 |
| Sync to S3-compatible storage | MVP week 4 |
| Log segment rollover (`000001.jsonl`, ...) | When logs get large |
