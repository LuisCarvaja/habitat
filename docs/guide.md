# Using Habitat

Habitat runs agents that keep working across machines. This guide covers
what you can do today with the `habitat` command, from creating an agent to
moving it to another computer. How each piece works inside is in
[architecture](architecture/); why it works that way is in
[decisions](decisions/).

Habitat is a developer preview: commands may still change.

## The idea in one minute

An agent has three parts:

| Part | What it is | In Habitat |
| --- | --- | --- |
| **Mind** | The model that thinks | Any provider: OpenRouter, Anthropic, OpenAI, Fireworks, Ollama |
| **Body** | Where it acts | A VM of its own (default), or your computer |
| **History** | Who it is: what it did, remembers and produced | A folder on disk; the only part that lasts |

Every step the agent takes is written to its log before it continues. If the
machine stops, `habitat run` continues from the last step without paying
for model answers twice. Because the history is the agent, you can move it
to another machine and it keeps working there.

Each agent has a **goal**, a **done condition**, a **budget** in dollars and
a **lifetime** in days. It works until the goal is met, the budget is spent,
or you stop it.

## Install and set up

Today Habitat is built from source (installers will follow):

```bash
git clone https://github.com/LuisCarvaja/habitat
cd habitat
cargo run -q -- --help
```

In this guide `habitat` means `cargo run -q --` inside the repository.

**A model.** Set the key of the provider you use, in the terminal where you
run Habitat:

| Provider | Variable | Mind looks like |
| --- | --- | --- |
| OpenRouter (hundreds of models) | `OPENROUTER_API_KEY` | `openrouter/deepseek/deepseek-v4.1-flash-1017` |
| Anthropic | `ANTHROPIC_API_KEY` | `anthropic/claude-sonnet-5-5` |
| OpenAI or compatible | `OPENAI_API_KEY` (`OPENAI_BASE_URL`) | `openai/<model>` |
| Fireworks | `FIREWORKS_API_KEY` | `fireworks/<model>` |
| Ollama (local, free) | none | `ollama/qwen3` |

```powershell
# PowerShell: read the key from your secret vault rather than typing it
$env:OPENROUTER_API_KEY = Get-Secret -Name OpenRouter -AsPlainText
```

**A body.** Agents run in their own VM by default. Check what your machine
can do:

```bash
habitat bodies
```

- **Windows:** turn on Windows Hypervisor Platform once (PowerShell as
  administrator: `Enable-WindowsOptionalFeature -Online -FeatureName
  HypervisorPlatform -All`, then restart) and install QEMU (`winget install
  SoftwareFreedomConservancy.QEMU`).
- **Linux:** install QEMU; KVM makes it fast.
- **macOS:** install QEMU (`brew install qemu`).

The VM's Linux image is downloaded on the first VM run, once it is
published (tag `image-v0.1.0`). Until then, build it on Linux or WSL with
`images/build.sh ~/.habitat/images/x86_64`.

**Where things live.** Everything is in `~/.habitat` (or `HABITAT_HOME`,
or `--home`). To try things without touching your real agents:

```powershell
$env:HABITAT_HOME = "$HOME\habitat-test"
```

## Your first agent

```bash
habitat create notes --goal "Write notes.md with today's date and the output of uname -a" \
  --done "notes.md exists" --mind openrouter/deepseek/deepseek-v4.1-flash-1017
habitat run notes
```

You see each step as it happens: what the agent thought, which tool it used
and how it ended. When it calls `finish`, the goal is met and the agent
retires. Then:

```bash
habitat status notes      # goal, state, spend, permissions
habitat log notes         # every step, in order
```

What it produced is in its workspace: `~/.habitat/agents/notes/workspace/`.

## Define an agent in a file

For anything beyond a one-liner, write the agent as Markdown: settings on
top, its prompt below. You write the prompt; Habitat adds only facts (the
date, the goal, the budget, where it runs, its tools).

```markdown
---
name: hn-digest
mind: openrouter/deepseek/deepseek-v4.1-flash-1017
goal: Summarize today's top 5 stories on https://news.ycombinator.com
done_when: report.md has, for each story, a title, links and a summary
budget_usd: 1
ttl_days: 1
tools: [web.fetch, file.write, file.read, memory.save]
---
# Role
You are a tech news analyst writing for busy engineers.
```

```bash
habitat create --from examples/hn-digest.md
habitat run hn-digest
```

| Setting | Meaning |
| --- | --- |
| `name`, `description` | Name (a-z, 0-9, `-`, `_`) and a one-line description |
| `mind` | Default model |
| `goal`, `done_when` | What to achieve, and how you will check it |
| `budget_usd`, `ttl_days` | Spend limit (default 10) and lifetime (default 30) |
| `tools` | Tools it may use; all if omitted. `finish` is always there |
| `allow_domains` | Domains `web.fetch` may reach; `*` or omitted means any |
| `body` | `vm` (default) or `host` |
| `reasoning` | Reasoning effort: `low`, `medium`, `high`... |
| `compact_at`, `context_window` | When to summarize old steps; the model's window if the provider does not publish it |
| `max_steps` | Stop after this many steps per run |

A plain `AGENTS.md` works as a definition too (pass `--goal` and `--done`).
An `AGENTS.md` inside the agent's workspace is read as project context.
Full reference: [agent-definition.md](architecture/agent-definition.md).

## What an agent can use

| Tool | What it does |
| --- | --- |
| `web.fetch` | Reads a web page as text, keeping its links |
| `file.read`, `file.write` | Reads and writes files in its workspace |
| `shell` | Runs commands: in its VM, or on your computer if you granted it |
| `memory.save`, `memory.forget` | Keeps or drops facts it wants to remember |
| `sleep` | Sleeps until a time |
| `finish` | Declares the goal met |
| `browser.open` | Opens a page in your browser (host only, with a grant) |

## Where it runs

| | `vm` (default) | `host` |
| --- | --- | --- |
| Where | Its own Linux VM | Your computer, as you |
| Sees | Only its workspace | What you grant |
| Network | None inside the VM; `web.fetch` runs outside, within `allow_domains` | `web.fetch` as above; `shell` reaches whatever you can |
| `shell` | Always, isolated (Linux, busybox) | Only with `habitat grant --shell` |

```bash
habitat run notes --body vm      # default
habitat run notes --body host    # on your computer
```

The VM is thrown away after each run; its workspace is copied back to your
disk after every command, so nothing is lost.

**Permissions on your computer.** On the host an agent acts as you, so it
needs your grant for everything beyond its workspace:

```bash
habitat grant notes --shell --read ~/Documents/taxes --write ~/Documents/drafts
habitat status notes                 # shows its grants
habitat revoke notes --shell         # without options: all
```

Grants belong to this machine: they are not moved with the agent and are
dropped when it moves or retires. A revoke stops the agent at its next
action, even mid-run. Every grant and revoke is in its log.

## Watch and steer

| Command | Use |
| --- | --- |
| `habitat list` | All agents, their state and wake time |
| `habitat status NAME` | Goal, state, mind, spend, grants |
| `habitat log NAME` | Every step; `--json` for raw entries |
| `habitat memory NAME` | Facts it saved and its latest summary |
| `habitat set NAME --mind ...` | Change its default model |
| `habitat set NAME --from FILE` | New prompt (same goal) |
| `habitat run NAME --mind ...` | Use another model for one run |

Stop a run with Ctrl+C at any time. `habitat run NAME` again continues where
it stopped: earlier steps are replayed from the log (shown in one line), not
paid for again.

Long runs summarize older steps automatically to stay within the model's
context; the summary is a recorded step too.

## Its life

| Command | What happens |
| --- | --- |
| `habitat sleep NAME --until 2h` | Sleeps until a time (`2h`, `3d`, `2026-12-05T08:00:00Z`). The agent can also sleep itself |
| `habitat wake NAME` | Wakes it now |
| `habitat mutate NAME --goal ... --done ...` | A new goal; memory and files stay. `--from FILE` changes goal and prompt together; `--add-budget 2` adds dollars |
| `habitat retire NAME --reason ...` | Stops it for good; it leaves `legacy.md`: what it did, spent and learned |

An agent that meets its goal retires by itself and leaves its legacy too.
`mutate` brings a retired agent back with a new goal.

Sleeping agents do not wake by themselves yet: run them after their wake
time.

## Move it to another machine

```bash
# On the old machine
habitat move notes --to notes.habitat        # asks for a passphrase
# Copy notes.habitat over, then on the new machine
habitat import notes.habitat                 # asks for it again
habitat run notes                            # continues from its last step
```

The bundle is encrypted. Instead of a passphrase you can use the receiving
machine's key:

```bash
habitat key > server.pub                                     # on the server, once
habitat move notes --to notes.habitat --recipient server.pub # on the laptop
habitat import notes.habitat                                 # on the server: nothing asked
```

The agent stops living on the old machine when it moves: it never runs in
two places. Keep your passphrase, and back up `~/.habitat/identity.txt`:
without them a bundle cannot be opened.

## Files on disk

```text
~/.habitat/
  agents/<name>/
    agent.json            who it is: goal, limits, state, mind
    log/000000.jsonl      every step, one JSON line each
    workspace/            what it works on and produces
    legacy.md             when retired
    vm-console.log        the VM's console, for troubleshooting
  identity.txt            this machine's key (keep private, back up)
  grants.json             permissions on this machine
  images/x86_64/          the VM's Linux image
```

## When something goes wrong

| Message | What to do |
| --- | --- |
| `agent ... not found` | Check `HABITAT_HOME`; `habitat list` shows where it looks |
| `QEMU not found` | Install QEMU, open a new terminal, or run with `--body host` |
| `the VM did not start` | Read `vm-qemu.log` and `vm-console.log` in the agent's folder |
| `no mind` / key errors | `habitat set NAME --mind ...`; set the provider's key variable |
| `wrong passphrase or key` | Nothing was changed; try again with the right one |
| It is asleep | `habitat wake NAME` |

## Not built yet

A network for the VM through an allow-listed broker, secrets the agent uses
without seeing, Chromium inside the VM, waking on time by itself, remote
bodies over SSH, and installers. See the roadmap in the
[README](../README.md).
