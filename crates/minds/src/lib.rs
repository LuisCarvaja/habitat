//! Minds are the models an agent thinks with.
//!
//! A mind is swappable: the same agent can think with Claude today and with a
//! local model in Ollama tomorrow, because everything it needs to continue is
//! in its history, not in the model.
//!
//! Supported providers, named as `provider/model`:
//!
//! | Spec | Endpoint | Key |
//! | --- | --- | --- |
//! | `anthropic/<model>` | `https://api.anthropic.com` (`ANTHROPIC_BASE_URL`) | `ANTHROPIC_API_KEY` |
//! | `openai/<model>` | `https://api.openai.com/v1` (`OPENAI_BASE_URL`) | `OPENAI_API_KEY` |
//! | `openrouter/<vendor>/<model>` | `https://openrouter.ai/api/v1` (`OPENROUTER_BASE_URL`) | `OPENROUTER_API_KEY` |
//! | `fireworks/<model>` | `https://api.fireworks.ai/inference/v1` (`FIREWORKS_BASE_URL`) | `FIREWORKS_API_KEY` |
//! | `ollama/<model>` | `http://localhost:11434/v1` (`OLLAMA_HOST`) | none |
//!
//! `openai/` works with any other OpenAI-compatible server (vLLM, LM Studio,
//! ...) by setting `OPENAI_BASE_URL`. When a provider reports the cost of a
//! call (OpenRouter does), that cost is used.
//!
//! See `docs/architecture/minds.md`.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::time::Duration;

/// A message in a conversation with a model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Message {
    /// `user` or `assistant`.
    pub role: String,
    /// Plain text content.
    pub content: String,
}

impl Message {
    /// A message from the user (the agent's runtime).
    pub fn user(content: impl Into<String>) -> Self {
        Self {
            role: "user".into(),
            content: content.into(),
        }
    }

    /// A message from the model.
    pub fn assistant(content: impl Into<String>) -> Self {
        Self {
            role: "assistant".into(),
            content: content.into(),
        }
    }
}

/// What is sent to a model. Its digest is recorded in the log, so a changed
/// prompt is noticed when an agent resumes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelRequest {
    /// Instructions for the model, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system: Option<String>,
    /// The conversation so far.
    pub messages: Vec<Message>,
    /// Upper bound on the answer's length.
    pub max_tokens: u32,
}

/// Tokens counted by the provider.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Usage {
    /// Tokens read by the model.
    pub input_tokens: u64,
    /// Tokens written by the model.
    pub output_tokens: u64,
}

/// What a model answered.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelResponse {
    /// The answer's text.
    pub text: String,
    /// The exact model that answered, as reported by the provider.
    pub model: String,
    /// Tokens counted by the provider.
    pub usage: Usage,
    /// Cost in US dollars, when a price is known. `None` means unknown, not free.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
}

/// Price of a model in US dollars per million tokens.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Pricing {
    /// Dollars per million input tokens.
    pub input_per_mtok: f64,
    /// Dollars per million output tokens.
    pub output_per_mtok: f64,
}

impl Pricing {
    /// A model that costs nothing per token, such as one running locally.
    pub const FREE: Pricing = Pricing {
        input_per_mtok: 0.0,
        output_per_mtok: 0.0,
    };

    /// Cost of the given usage.
    pub fn cost(&self, usage: Usage) -> f64 {
        (usage.input_tokens as f64 * self.input_per_mtok
            + usage.output_tokens as f64 * self.output_per_mtok)
            / 1_000_000.0
    }
}

/// Errors from a mind.
#[derive(Debug, thiserror::Error)]
pub enum MindError {
    /// The spec is not `provider/model` or names an unknown provider.
    #[error(
        "invalid mind `{0}`: use anthropic/<model>, openai/<model>, openrouter/<vendor>/<model>, fireworks/<model> or ollama/<model>"
    )]
    InvalidSpec(String),
    /// A required API key is not set.
    #[error("{0} is not set")]
    MissingKey(&'static str),
    /// The provider could not be reached.
    #[error("cannot reach {url}: {message}")]
    Unreachable {
        /// Endpoint called.
        url: String,
        /// Transport error.
        message: String,
    },
    /// The provider answered with an error.
    #[error("{provider} returned HTTP {status}: {message}")]
    Provider {
        /// Provider name.
        provider: &'static str,
        /// HTTP status code.
        status: u16,
        /// Error message from the provider.
        message: String,
    },
    /// The answer did not have the expected shape.
    #[error("unexpected answer from {provider}: {message}")]
    BadResponse {
        /// Provider name.
        provider: &'static str,
        /// What was wrong.
        message: String,
    },
}

/// Something an agent can think with.
pub trait Mind {
    /// The spec this mind was built from, for example `anthropic/claude-sonnet-5-5`.
    fn spec(&self) -> &str;
    /// Sends a request and waits for the answer.
    fn complete(&self, request: &ModelRequest) -> Result<ModelResponse, MindError>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Provider {
    Anthropic,
    OpenAi,
    OpenRouter,
    Fireworks,
    Ollama,
}

impl Provider {
    fn name(self) -> &'static str {
        match self {
            Provider::Anthropic => "anthropic",
            Provider::OpenAi => "openai",
            Provider::OpenRouter => "openrouter",
            Provider::Fireworks => "fireworks",
            Provider::Ollama => "ollama",
        }
    }
}

/// A mind reached over HTTP.
#[derive(Debug, Clone)]
pub struct HttpMind {
    spec: String,
    provider: Provider,
    model: String,
    base_url: String,
    api_key: Option<String>,
    pricing: Option<Pricing>,
    timeout: Duration,
}

impl HttpMind {
    /// Builds a mind from a `provider/model` spec, reading endpoints and keys
    /// from the environment.
    pub fn from_spec(spec: &str) -> Result<Self, MindError> {
        Self::from_spec_with(spec, |name| std::env::var(name).ok())
    }

    /// Like [`HttpMind::from_spec`], with a custom way to read settings.
    pub fn from_spec_with(
        spec: &str,
        env: impl Fn(&str) -> Option<String>,
    ) -> Result<Self, MindError> {
        let (provider, model) = spec
            .split_once('/')
            .filter(|(_, model)| !model.is_empty())
            .ok_or_else(|| MindError::InvalidSpec(spec.to_owned()))?;
        let provider = match provider {
            "anthropic" => Provider::Anthropic,
            "openai" => Provider::OpenAi,
            "openrouter" => Provider::OpenRouter,
            "fireworks" => Provider::Fireworks,
            "ollama" => Provider::Ollama,
            _ => return Err(MindError::InvalidSpec(spec.to_owned())),
        };
        let (base_url, api_key, pricing) = match provider {
            Provider::Anthropic => (
                env("ANTHROPIC_BASE_URL").unwrap_or_else(|| "https://api.anthropic.com".into()),
                Some(env("ANTHROPIC_API_KEY").ok_or(MindError::MissingKey("ANTHROPIC_API_KEY"))?),
                None,
            ),
            Provider::OpenAi => (
                env("OPENAI_BASE_URL").unwrap_or_else(|| "https://api.openai.com/v1".into()),
                env("OPENAI_API_KEY"),
                None,
            ),
            Provider::OpenRouter => (
                env("OPENROUTER_BASE_URL").unwrap_or_else(|| "https://openrouter.ai/api/v1".into()),
                Some(env("OPENROUTER_API_KEY").ok_or(MindError::MissingKey("OPENROUTER_API_KEY"))?),
                None,
            ),
            Provider::Fireworks => (
                env("FIREWORKS_BASE_URL")
                    .unwrap_or_else(|| "https://api.fireworks.ai/inference/v1".into()),
                Some(env("FIREWORKS_API_KEY").ok_or(MindError::MissingKey("FIREWORKS_API_KEY"))?),
                None,
            ),
            Provider::Ollama => {
                let host = env("OLLAMA_HOST").unwrap_or_else(|| "http://localhost:11434".into());
                let host = if host.starts_with("http") {
                    host
                } else {
                    format!("http://{host}")
                };
                (
                    format!("{}/v1", host.trim_end_matches('/')),
                    None,
                    Some(Pricing::FREE),
                )
            }
        };
        // Fireworks names models `accounts/<account>/models/<name>`; accept the
        // short name for its own catalog.
        let model = if provider == Provider::Fireworks && !model.starts_with("accounts/") {
            format!("accounts/fireworks/models/{model}")
        } else {
            model.to_owned()
        };
        Ok(Self {
            spec: spec.to_owned(),
            provider,
            model,
            base_url: base_url.trim_end_matches('/').to_owned(),
            api_key,
            pricing,
            timeout: Duration::from_secs(300),
        })
    }

    /// Sets the price used to compute each answer's cost.
    pub fn with_pricing(mut self, pricing: Pricing) -> Self {
        self.pricing = Some(pricing);
        self
    }

    /// The price in use, if known.
    pub fn pricing(&self) -> Option<Pricing> {
        self.pricing
    }

    /// True if the provider reports the cost of each call itself.
    pub fn reports_cost(&self) -> bool {
        self.provider == Provider::OpenRouter
    }

    fn post(
        &self,
        path: &str,
        headers: &[(&str, String)],
        body: &Value,
    ) -> Result<Value, MindError> {
        let url = format!("{}{path}", self.base_url);
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(self.timeout))
            .build()
            .into();
        let mut request = agent.post(&url).header("content-type", "application/json");
        for (name, value) in headers {
            request = request.header(*name, value);
        }
        let mut response = request
            .send_json(body)
            .map_err(|e| MindError::Unreachable {
                url: url.clone(),
                message: e.to_string(),
            })?;
        let status = response.status().as_u16();
        let text = response
            .body_mut()
            .read_to_string()
            .map_err(|e| MindError::Unreachable {
                url: url.clone(),
                message: e.to_string(),
            })?;
        let value: Value = serde_json::from_str(&text).unwrap_or(Value::String(text));
        if status >= 400 {
            let message = value["error"]["message"]
                .as_str()
                .or_else(|| value["error"].as_str())
                .map(str::to_owned)
                .unwrap_or_else(|| value.to_string());
            return Err(MindError::Provider {
                provider: self.provider.name(),
                status,
                message,
            });
        }
        Ok(value)
    }

    fn bad(&self, message: impl Into<String>) -> MindError {
        MindError::BadResponse {
            provider: self.provider.name(),
            message: message.into(),
        }
    }

    fn complete_anthropic(
        &self,
        request: &ModelRequest,
    ) -> Result<(String, String, Usage, Option<f64>), MindError> {
        let mut body = json!({
            "model": self.model,
            "max_tokens": request.max_tokens,
            "messages": request.messages,
        });
        if let Some(system) = &request.system {
            body["system"] = json!(system);
        }
        let key = self.api_key.clone().unwrap_or_default();
        let answer = self.post(
            "/v1/messages",
            &[
                ("x-api-key", key),
                ("anthropic-version", "2023-06-01".to_owned()),
            ],
            &body,
        )?;
        let text = answer["content"]
            .as_array()
            .ok_or_else(|| self.bad("no `content`"))?
            .iter()
            .filter(|block| block["type"] == "text")
            .filter_map(|block| block["text"].as_str())
            .collect::<Vec<_>>()
            .join("");
        let usage = Usage {
            input_tokens: answer["usage"]["input_tokens"].as_u64().unwrap_or(0),
            output_tokens: answer["usage"]["output_tokens"].as_u64().unwrap_or(0),
        };
        let model = answer["model"].as_str().unwrap_or(&self.model).to_owned();
        Ok((text, model, usage, None))
    }

    fn complete_openai(
        &self,
        request: &ModelRequest,
    ) -> Result<(String, String, Usage, Option<f64>), MindError> {
        let mut messages = Vec::new();
        if let Some(system) = &request.system {
            messages.push(json!({"role": "system", "content": system}));
        }
        for message in &request.messages {
            messages.push(json!(message));
        }
        let body = json!({
            "model": self.model,
            "max_tokens": request.max_tokens,
            "messages": messages,
        });
        let mut headers: Vec<(&str, String)> = self
            .api_key
            .iter()
            .map(|key| ("authorization", format!("Bearer {key}")))
            .collect();
        if self.provider == Provider::OpenRouter {
            headers.push(("x-title", "Habitat AI".to_owned()));
        }
        let answer = self.post("/chat/completions", &headers, &body)?;
        let text = answer["choices"][0]["message"]["content"]
            .as_str()
            .ok_or_else(|| self.bad("no `choices[0].message.content`"))?
            .to_owned();
        let usage = Usage {
            input_tokens: answer["usage"]["prompt_tokens"].as_u64().unwrap_or(0),
            output_tokens: answer["usage"]["completion_tokens"].as_u64().unwrap_or(0),
        };
        let model = answer["model"].as_str().unwrap_or(&self.model).to_owned();
        // OpenRouter reports what the call cost, in credits (US dollars).
        let reported = answer["usage"]["cost"].as_f64();
        Ok((text, model, usage, reported))
    }
}

impl Mind for HttpMind {
    fn spec(&self) -> &str {
        &self.spec
    }

    fn complete(&self, request: &ModelRequest) -> Result<ModelResponse, MindError> {
        let (text, model, usage, reported) = match self.provider {
            Provider::Anthropic => self.complete_anthropic(request)?,
            _ => self.complete_openai(request)?,
        };
        Ok(ModelResponse {
            text,
            model,
            usage,
            // A cost reported by the provider beats one computed from prices.
            cost_usd: reported.or_else(|| self.pricing.map(|p| p.cost(usage))),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::thread;

    /// Serves one HTTP request with a canned answer and returns what it received.
    fn fake_server(status: u16, answer: Value) -> (String, thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let handle = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut head = String::new();
            let mut length = 0;
            let mut chunked = false;
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let lower = line.to_ascii_lowercase();
                if let Some(v) = lower.strip_prefix("content-length:") {
                    length = v.trim().parse().unwrap();
                }
                if lower.starts_with("transfer-encoding:") && lower.contains("chunked") {
                    chunked = true;
                }
                if line == "\r\n" {
                    break;
                }
                head.push_str(&line);
            }
            let mut body = Vec::new();
            if chunked {
                loop {
                    let mut size = String::new();
                    reader.read_line(&mut size).unwrap();
                    let size = usize::from_str_radix(size.trim(), 16).unwrap();
                    let mut chunk = vec![0; size + 2];
                    reader.read_exact(&mut chunk).unwrap();
                    if size == 0 {
                        break;
                    }
                    body.extend_from_slice(&chunk[..size]);
                }
            } else {
                body.resize(length, 0);
                reader.read_exact(&mut body).unwrap();
            }
            let payload = answer.to_string();
            let mut stream = stream;
            write!(
                stream,
                "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{payload}",
                payload.len()
            )
            .unwrap();
            // Compact the JSON body so tests can match on it.
            let body: Value = serde_json::from_slice(&body).unwrap();
            format!("{head}\n{body}")
        });
        (url, handle)
    }

    fn request() -> ModelRequest {
        ModelRequest {
            system: Some("Be brief.".into()),
            messages: vec![Message::user("Say hi")],
            max_tokens: 50,
        }
    }

    #[test]
    fn specs_are_parsed_and_checked() {
        let env = |name: &str| (name == "ANTHROPIC_API_KEY").then(|| "k".to_owned());
        assert!(HttpMind::from_spec_with("anthropic/claude-sonnet-5-5", env).is_ok());
        assert!(HttpMind::from_spec_with("ollama/qwen3", env).is_ok());
        assert!(matches!(
            HttpMind::from_spec_with("anthropic/x", |_| None),
            Err(MindError::MissingKey("ANTHROPIC_API_KEY"))
        ));
        for bad in ["claude", "anthropic/", "acme/model"] {
            assert!(matches!(
                HttpMind::from_spec_with(bad, env),
                Err(MindError::InvalidSpec(_))
            ));
        }
        let ollama = HttpMind::from_spec_with("ollama/qwen3", |n| {
            (n == "OLLAMA_HOST").then(|| "0.0.0.0:11434".to_owned())
        })
        .unwrap();
        assert_eq!(ollama.base_url, "http://0.0.0.0:11434/v1");
        assert_eq!(ollama.pricing(), Some(Pricing::FREE));
    }

    #[test]
    fn anthropic_requests_and_answers() {
        let (url, server) = fake_server(
            200,
            json!({
                "model": "claude-sonnet-5-5",
                "content": [{"type": "text", "text": "Hi!"}],
                "usage": {"input_tokens": 1000, "output_tokens": 2000}
            }),
        );
        let mind = HttpMind::from_spec_with("anthropic/claude-sonnet-5-5", |name| match name {
            "ANTHROPIC_API_KEY" => Some("secret".into()),
            "ANTHROPIC_BASE_URL" => Some(url.clone()),
            _ => None,
        })
        .unwrap()
        .with_pricing(Pricing {
            input_per_mtok: 3.0,
            output_per_mtok: 15.0,
        });
        let answer = mind.complete(&request()).unwrap();
        assert_eq!(answer.text, "Hi!");
        assert_eq!(answer.usage.output_tokens, 2000);
        assert!((answer.cost_usd.unwrap() - 0.033).abs() < 1e-9);

        let sent = server.join().unwrap();
        assert!(sent.starts_with("POST /v1/messages"));
        assert!(sent.contains("x-api-key: secret"));
        assert!(sent.contains("\"system\":\"Be brief.\""));
    }

    #[test]
    fn openai_compatible_requests_and_answers() {
        let (url, server) = fake_server(
            200,
            json!({
                "model": "qwen3",
                "choices": [{"message": {"role": "assistant", "content": "Hello"}}],
                "usage": {"prompt_tokens": 7, "completion_tokens": 2}
            }),
        );
        let mind = HttpMind::from_spec_with("ollama/qwen3", |name| {
            (name == "OLLAMA_HOST").then(|| url.clone())
        })
        .unwrap();
        let answer = mind.complete(&request()).unwrap();
        assert_eq!(answer.text, "Hello");
        assert_eq!(answer.usage.input_tokens, 7);
        assert_eq!(answer.cost_usd, Some(0.0));

        let sent = server.join().unwrap();
        assert!(sent.starts_with("POST /v1/chat/completions"));
        assert!(sent.contains("\"role\":\"system\""));
        assert!(!sent.to_ascii_lowercase().contains("authorization"));
    }

    #[test]
    fn openrouter_uses_the_cost_it_reports() {
        let (url, server) = fake_server(
            200,
            json!({
                "model": "moonshotai/kimi-k2",
                "choices": [{"message": {"role": "assistant", "content": "Hola"}}],
                "usage": {"prompt_tokens": 100, "completion_tokens": 50, "cost": 0.00042}
            }),
        );
        let mind = HttpMind::from_spec_with("openrouter/moonshotai/kimi-k2", |name| match name {
            "OPENROUTER_API_KEY" => Some("or-key".into()),
            "OPENROUTER_BASE_URL" => Some(url.clone()),
            _ => None,
        })
        .unwrap();
        assert!(mind.reports_cost());
        let answer = mind.complete(&request()).unwrap();
        assert_eq!(answer.cost_usd, Some(0.00042));

        let sent = server.join().unwrap();
        assert!(sent.contains("authorization: Bearer or-key"));
        assert!(sent.contains("\"model\":\"moonshotai/kimi-k2\""));
    }

    #[test]
    fn fireworks_accepts_short_model_names() {
        let env = |name: &str| (name == "FIREWORKS_API_KEY").then(|| "fw".to_owned());
        let short = HttpMind::from_spec_with("fireworks/glm-5p3-flash", env).unwrap();
        assert_eq!(short.model, "accounts/fireworks/models/glm-5p3-flash");
        assert_eq!(short.base_url, "https://api.fireworks.ai/inference/v1");
        let full = HttpMind::from_spec_with("fireworks/accounts/me/models/custom", env).unwrap();
        assert_eq!(full.model, "accounts/me/models/custom");
        assert!(matches!(
            HttpMind::from_spec_with("fireworks/x", |_| None),
            Err(MindError::MissingKey("FIREWORKS_API_KEY"))
        ));
    }

    #[test]
    fn provider_errors_are_reported() {
        let (url, _server) = fake_server(
            401,
            json!({"type": "error", "error": {"type": "authentication_error", "message": "invalid x-api-key"}}),
        );
        let mind = HttpMind::from_spec_with("anthropic/claude-sonnet-5-5", |name| match name {
            "ANTHROPIC_API_KEY" => Some("bad".into()),
            "ANTHROPIC_BASE_URL" => Some(url.clone()),
            _ => None,
        })
        .unwrap();
        let err = mind.complete(&request()).unwrap_err();
        assert!(matches!(err, MindError::Provider { status: 401, .. }));
        assert!(err.to_string().contains("invalid x-api-key"));
    }
}
