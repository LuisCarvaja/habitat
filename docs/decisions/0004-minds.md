# 0004: Swappable minds and model cost

- Status: Proposed
- Date: 2026-12-03

## Context

Agents call models through a mind. Three questions need an answer before the
agent loop is built on top:

1. When an agent resumes, possibly with a different model, which recorded
   answers can it reuse?
2. How does the runtime talk to providers?
3. How does it know what a call cost, so the budget means something?

## Decision

1. **Replay by request digest.** Each model call records a SHA-256 of the
   request. A recorded answer is replayed when the digest matches, whatever
   mind is used now. A different digest is a divergence. Changing models is a
   normal part of an agent's life; changing the prompt of a past step is not.
2. **Blocking HTTP with `ureq` and rustls.** Two API shapes cover the field:
   the Anthropic Messages API and the OpenAI Chat Completions API (also used
   by OpenRouter, Fireworks, Ollama, vLLM and LM Studio). OpenRouter and
   Fireworks get their own names so that one key reaches many models. No async runtime: a step waits
   for one answer at a time, and a blocking client keeps the binary small and
   the code simple. We can move to async when one body runs many agents.
3. **Explicit prices, no built-in table.** Cost is computed from token usage
   and prices given by the user, unless the provider reports the cost itself
   (OpenRouter does); a reported cost always wins. Local models are free. With no price, the
   cost is recorded as unknown and does not count toward the budget, with a
   warning.

## Alternatives

- **Match on mind name for replay.** Would force a full re-run, and new
  model costs, every time an agent changes models.
- **A provider SDK or a gateway such as LiteLLM.** More providers for free, but
  adds a Python or Node dependency, or a service to run, for what are two
  HTTP calls.
- **A built-in price table.** Convenient, but it goes stale and a stale price
  makes the budget silently wrong. We may add one later, fetched and dated.

## Consequences

- An agent's past answers are reused across models and machines; moving is
  free of model cost.
- Editing a prompt in an agent's code breaks replay of that step. We will need
  a way to branch the history from that step.
- Users must pass prices for paid models to get budget enforcement.
