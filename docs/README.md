# Habitat documentation

- **Architecture** explains how each part works today.
  - [Local history](architecture/local-history.md): how an agent's history is stored on disk.
  - [Runner](architecture/runner.md): how steps are recorded, replayed and resumed.
  - [Minds](architecture/minds.md): how agents call models, and how cost and budget are tracked.
  - [Agent definition](architecture/agent-definition.md): how authors define agents in Markdown, and AGENTS.md.
  - [Agent loop](architecture/agent-loop.md): how an agent chooses tools until its goal is met.
  - [Memory](architecture/memory.md): how an agent keeps long runs small and remembers facts.
  - [Lifecycle](architecture/lifecycle.md): sleep, new goals, retirement with a legacy, and moving between machines.
- **Decisions** records why things are the way they are.
  - [How we record decisions](decisions/README.md)
  - [0001: Rust for the core, daemon and CLI](decisions/0001-rust.md)
  - [0002: JSON Lines for the log](decisions/0002-jsonl-log.md)
  - [0003: Resume semantics](decisions/0003-resume-semantics.md)
  - [0004: Swappable minds and model cost](decisions/0004-minds.md)
  - [0005: The agent loop](decisions/0005-agent-loop.md)
  - [0006: Memory](decisions/0006-memory.md)
  - [0007: Agents are defined by their authors](decisions/0007-agent-definition.md)
  - [0008: Lifecycle](decisions/0008-lifecycle.md)
- **Specification**: [history format v0](../spec/history-v0.md), the contract other implementations can follow.

Architecture docs describe the code as it is. When code and docs disagree,
the docs are wrong: please open an issue.
