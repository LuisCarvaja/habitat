# Agent loop

The agent loop lets an agent work on its own: its mind chooses tools, the
runner runs them, until the agent says its goal is met.
Code: [`crates/runtime/src/agent.rs`](../../crates/runtime/src/agent.rs) and
[`crates/runtime/src/tools.rs`](../../crates/runtime/src/tools.rs).
Decision: [0005: The agent loop](../decisions/0005-agent-loop.md).

## Defining an agent

```powershell
habitat create prices `
  --goal "Track this week's prices of our 5 suppliers" `
  --done "report.md lists every supplier with this week's price" `
  --mind openrouter/<vendor>/<model> `
  --instructions instructions.md `
  --budget 2
habitat run prices
```

| Part | Where it lives | Changed with |
| --- | --- | --- |
| Goal and done condition | Manifest and the `born` record | Fixed at creation |
| Instructions | Full text in an `instructions` record; digest in the manifest | `habitat set NAME --instructions FILE` |
| Default mind | `mind` record and the manifest | `habitat set NAME --mind SPEC`, or `run --mind` for one run |
| Budget | Manifest | Fixed at creation (for now) |

Every change of instructions or mind is a new record, so the history says
what the agent was told, and by which model it thought, at every point.

## The prompt

The system prompt is built from the agent's definition:

1. Who it is (its name) and that it is a long-lived agent whose steps are recorded.
2. Its goal and its done condition.
3. Its budget, and the rule to call `finish` only when the done condition is met.
4. Its tools.
5. Its instructions, under "Instructions from your owner".
6. Its facts, under "What you remember" (see [memory.md](memory.md)).

The conversation starts with one user message ("Start working on your goal
now.") and grows with each answer and each tool result.

## The loop

```mermaid
flowchart TD
    A[Think: ask the mind<br/>or replay its recorded answer] --> B{Tool calls?}
    B -- none --> C[Nudge: continue or call finish] --> A
    B -- yes --> D[Act: one step per tool call<br/>run, or replay its recorded result]
    D --> E{finish called?}
    E -- no --> A
    E -- yes --> F[Agent retired]
    A -. step limit or budget .-> G[Stop; run again to continue]
```

- Every answer and every tool call is a step, numbered in order. Step 1 is the
  first answer, step 2 its first tool call, and so on.
- **Replay.** On a new run, recorded answers and results are replayed and the
  conversation is rebuilt from them, exactly as it was. The first step with no
  result is where real work resumes. An answer interrupted mid-call is asked
  again; a tool interrupted mid-call is resumed by its effect (see
  [runner.md](runner.md)).
- **Errors are results.** A tool that fails, or an unknown tool, returns
  `{"error": "..."}` to the model, which can try something else. A model that
  cannot be reached stops the run; running again resumes at that step.
- **Stopping.** The run stops when the agent calls `finish` (the agent is then
  retired and its summary is kept in the log), when the budget is spent, or at
  `--max-steps` (default 60, counting steps already in the log). Running again
  with a higher limit continues.

## Tools

| Tool | Effect | What it does |
| --- | --- | --- |
| `web.fetch` | Read | GET a page and return its text, HTML tags removed, cut at 12,000 characters |
| `file.read` | Read | Read a file from the agent's workspace |
| `file.write` | External | Write a file in the agent's workspace |
| `memory.save` | Read | Remember a fact (see [memory.md](memory.md)) |
| `memory.forget` | Read | Forget a fact |
| `finish` | Read | Declare the goal met, with a summary |

The workspace is `<agent folder>/workspace`. File paths must be relative and
cannot use `..`.

`web.fetch` can reach any domain unless `run` is given `--allow-domain`
(repeatable), which limits it to those domains and their subdomains. The
egress broker will enforce this for every body; today the tools run in the
CLI process on your machine.

## Not built yet

- A browser tool (Chromium in the body).
- Running tools inside a microVM body.
- Asking a human before a risky external action.
