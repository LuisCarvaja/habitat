# 0007: Agents are defined by their authors

- Status: Accepted
- Date: 2026-12-04

## Context

Habitat is infrastructure: it runs other people's agents. After the first
real run produced a shallow report, we added advice about doing good work to
Habitat's own system prompt. That was the wrong layer. How an agent should do
its job belongs to whoever writes the agent; the runtime should only say
where the agent is and what it can do. Authors also need room for much more
context than a goal and one instruction file.

## Decision

1. **An agent is a Markdown file**: optional YAML frontmatter with the
   settings Habitat enforces (goal, done condition, mind, budget, lifetime,
   tools, allowed domains, reasoning, memory and step limits) and a body with
   the author's prompt.
2. **The body is used verbatim.** Habitat's own prompt is a short, neutral
   contract about the runtime: goal and check, tools, budget, recorded steps,
   memory and `finish`. No advice on how to do the work.
3. **AGENTS.md is supported** two ways: a plain AGENTS.md is a valid
   definition (all body), and an AGENTS.md in the workspace is loaded as
   project context on every run.
4. **Goal, done condition, budget and lifetime are fixed at birth.** The rest
   of the definition can be updated with `habitat set --from`; every version
   is recorded in the log.
5. **No YAML dependency.** A small parser covers the subset these files use
   and rejects unknown keys.

## Alternatives

- **Keep Habitat's quality advice in the prompt.** Makes demos look better
  but imposes one way of working on every agent and competes with the
  author's prompt.
- **TOML or JSON for settings.** Fine for machines, but the community already
  writes agents as Markdown with YAML frontmatter (subagent files, rules
  files) and AGENTS.md has no frontmatter at all.
- **A full YAML library.** More syntax supported, but a larger dependency for
  a dozen keys, and YAML's surprises (implicit types) are worse than a clear
  error.

## Consequences

- Authors own the quality of their agents; Habitat owns that they run,
  resume, stay in budget and can be audited.
- Definition files can live in the author's repository, be reviewed in pull
  requests and be reused.
- Agents written for other tools can be brought to Habitat by adding a
  frontmatter, or by passing goal and done condition as flags.
