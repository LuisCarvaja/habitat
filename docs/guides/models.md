# Models

A mind is written `provider/model`:

| Provider | Key | Example |
| --- | --- | --- |
| `openrouter` | `OPENROUTER_API_KEY` | `openrouter/deepseek/deepseek-v4.1-flash-1017` |
| `anthropic` | `ANTHROPIC_API_KEY` | `anthropic/claude-sonnet-5-5` |
| `openai` | `OPENAI_API_KEY` | `openai/<model>`; any compatible API with `OPENAI_BASE_URL` |
| `fireworks` | `FIREWORKS_API_KEY` | `fireworks/<model>` (short names expand to `accounts/fireworks/models/<model>`) |
| `ollama` | none | `ollama/qwen3`; `OLLAMA_HOST` for another address |

Each provider's address can be changed with `<PROVIDER>_BASE_URL`.

## Choosing the mind

```bash
habitat create a --mind openrouter/deepseek/deepseek-v4.1-flash-1017   # at creation
habitat set a --mind anthropic/claude-sonnet-5-5                       # its default from now on
habitat run a --mind ollama/qwen3                                      # this run only
```

Switching models mid-life is safe: steps already recorded are replayed, not
asked again.

## Cost and budget

The budget is checked before every model call. Habitat uses the cost the
provider reports (OpenRouter does); otherwise pass prices per million tokens:

```bash
habitat run a --price-in 0.27 --price-out 1.10
```

Ollama costs nothing. `habitat status` shows what was spent.

## Reasoning

```bash
habitat run a --reasoning high
```

Or `reasoning:` in the definition. Supported by OpenRouter and OpenAI-style
providers; the model's reasoning is kept in the log and sent back on the next
step.

## Context and summaries

Habitat summarizes older steps when the conversation passes a quarter of the
model's context window (between 8,000 and 128,000 tokens; 24,000 when the
window is unknown). Override with `--compact-at` or `compact_at:`. Details:
[Memory](../architecture/memory.md).
