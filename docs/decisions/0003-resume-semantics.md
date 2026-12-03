# 0003: Resume semantics

- Status: Proposed
- Date: 2026-12-03

## Context

An agent can lose its body at any moment: in the middle of a step, between
two steps, or while moving. When a new body opens the history, it must decide
for each step whether to reuse a recorded result, run the action again, or
check first. A wrong choice either wastes money (calling the model twice) or
does damage (sending the same email twice).

## Options

### A. Replay the whole agent from the start, re-running every action

Simple, but every resume pays for every model call again and repeats every
external effect. Unacceptable for long-lived agents.

### B. Snapshot the process memory and restore it

What live migration does. Needs the same CPU architecture and runtime on both
sides, and still cannot tell whether an email left before the snapshot.
Rejected in the spec's non-goals.

### C. Record every result; replay committed steps; resume interrupted steps by effect

- Committed steps (result in the log) are replayed from the log, never re-run.
- Interrupted `Read` and `Model` steps run again.
- Interrupted `External` steps run again with `resumed = true` and an
  idempotency key, and the tool checks whether its effect already happened.
- A different tool at a recorded step is a divergence error, not a guess.

This is the approach of durable execution engines such as Temporal and Restate,
applied to agent steps.

## Decision

Option C.

## Consequences

- Moving an agent costs no extra model calls and never repeats a committed effect.
- Every external tool must accept an idempotency key and be able to check it.
  Tools that cannot check must be treated with care: we will add a policy to
  ask a human before re-running an interrupted external step whose tool cannot
  check.
- Agents whose code changes between runs will hit divergence errors. We will
  need a way to resolve them (for example, branching the history from the
  divergent step).
