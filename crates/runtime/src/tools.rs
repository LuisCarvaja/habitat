//! Built-in tools an agent can use.
//!
//! Each tool declares its [`Effect`], which decides how an interrupted call is
//! resumed (see the crate docs). Tools never fail the run: an error becomes a
//! result the model can read (`{"error": "..."}`), so the model can recover.
//!
//! | Tool | Effect | What it does |
//! | --- | --- | --- |
//! | `web.fetch` | Read | GET a web page and return its text |
//! | `file.read` | Read | Read a file from the agent's workspace |
//! | `file.write` | External | Write a file in the agent's workspace |
//! | `finish` | Read | Declare the goal met (handled by the agent loop) |

use crate::{Effect, StepContext};
use habitat_broker::EgressPolicy;
use habitat_minds::ToolSpec;
use serde_json::{Value, json};
use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

/// Name of the tool that ends the run.
pub const FINISH: &str = "finish";

/// Most characters of a page or file returned to the model.
pub const MAX_CONTENT_CHARS: usize = 12_000;

/// Something the agent can do.
pub trait Tool {
    /// Name, description and input schema shown to the model.
    fn spec(&self) -> ToolSpec;
    /// How an interrupted call is resumed.
    fn effect(&self) -> Effect;
    /// Runs the tool. An `Err` is shown to the model as an error result.
    fn call(&self, ctx: &StepContext, input: &Value) -> Result<Value, String>;
}

/// The built-in tools, working in `workspace`.
pub fn builtin(workspace: &Path, egress: Option<EgressPolicy>) -> Vec<Box<dyn Tool>> {
    vec![
        Box::new(WebFetch { egress }),
        Box::new(FileRead {
            workspace: workspace.to_owned(),
        }),
        Box::new(FileWrite {
            workspace: workspace.to_owned(),
        }),
    ]
}

/// The `finish` tool's spec. The agent loop handles it.
pub fn finish_spec() -> ToolSpec {
    ToolSpec {
        name: FINISH.into(),
        description: "Call this once the goal's done condition is met. Explain how it was met; \
                      the run stops after this call."
            .into(),
        input_schema: json!({
            "type": "object",
            "properties": {
                "summary": {"type": "string", "description": "What was done and how the done condition is met."}
            },
            "required": ["summary"]
        }),
    }
}

/// `web.fetch`: GET a page over HTTP(S) and return its text.
pub struct WebFetch {
    /// Hosts the agent may reach. `None` allows any host.
    pub egress: Option<EgressPolicy>,
}

impl Tool for WebFetch {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "web.fetch".into(),
            description:
                "Fetch a web page with HTTP GET and return its readable text (HTML tags removed). \
                          Long pages are cut."
                    .into(),
            input_schema: json!({
                "type": "object",
                "properties": {"url": {"type": "string", "description": "An http:// or https:// URL."}},
                "required": ["url"]
            }),
        }
    }

    fn effect(&self) -> Effect {
        Effect::Read
    }

    fn call(&self, _: &StepContext, input: &Value) -> Result<Value, String> {
        let url = input["url"].as_str().ok_or("`url` is required")?;
        let host = host_of(url).ok_or("only http:// and https:// URLs are allowed")?;
        if let Some(policy) = &self.egress {
            if !policy.permits(&host) {
                return Err(format!("{host} is not in this agent's allowed domains"));
            }
        }
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(30)))
            .build()
            .into();
        let mut response = agent
            .get(url)
            .header(
                "user-agent",
                "HabitatAI/0.0 (+https://github.com/LuisCarvaja/habitat)",
            )
            .call()
            .map_err(|e| format!("cannot fetch {url}: {e}"))?;
        let status = response.status().as_u16();
        let content_type = response
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_owned();
        let mut raw = Vec::new();
        response
            .body_mut()
            .as_reader()
            .take(2_000_000)
            .read_to_end(&mut raw)
            .map_err(|e| format!("cannot read {url}: {e}"))?;
        let body = String::from_utf8_lossy(&raw);
        let text = if content_type.contains("html") || body.trim_start().starts_with('<') {
            html_to_text(&body)
        } else {
            body.into_owned()
        };
        let (content, truncated) = cut(&text, MAX_CONTENT_CHARS);
        Ok(json!({"url": url, "status": status, "content": content, "truncated": truncated}))
    }
}

/// `file.read`: read a text file from the workspace.
pub struct FileRead {
    /// The agent's workspace.
    pub workspace: PathBuf,
}

impl Tool for FileRead {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "file.read".into(),
            description:
                "Read a text file from your workspace. Paths are relative to the workspace.".into(),
            input_schema: json!({
                "type": "object",
                "properties": {"path": {"type": "string"}},
                "required": ["path"]
            }),
        }
    }

    fn effect(&self) -> Effect {
        Effect::Read
    }

    fn call(&self, _: &StepContext, input: &Value) -> Result<Value, String> {
        let rel = input["path"].as_str().ok_or("`path` is required")?;
        let path = inside(&self.workspace, rel)?;
        let text = fs::read_to_string(&path).map_err(|e| format!("cannot read {rel}: {e}"))?;
        let (content, truncated) = cut(&text, MAX_CONTENT_CHARS);
        Ok(json!({"path": rel, "content": content, "truncated": truncated}))
    }
}

/// `file.write`: write a text file in the workspace.
pub struct FileWrite {
    /// The agent's workspace.
    pub workspace: PathBuf,
}

impl Tool for FileWrite {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "file.write".into(),
            description: "Write a text file in your workspace, replacing it if it exists. \
                          Paths are relative to the workspace."
                .into(),
            input_schema: json!({
                "type": "object",
                "properties": {"path": {"type": "string"}, "content": {"type": "string"}},
                "required": ["path", "content"]
            }),
        }
    }

    fn effect(&self) -> Effect {
        // Writing the same content twice gives the same file, so a resumed
        // write is safe to repeat. It is still an effect outside the log.
        Effect::External
    }

    fn call(&self, _: &StepContext, input: &Value) -> Result<Value, String> {
        let rel = input["path"].as_str().ok_or("`path` is required")?;
        let content = input["content"].as_str().ok_or("`content` is required")?;
        let path = inside(&self.workspace, rel)?;
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        fs::write(&path, content).map_err(|e| format!("cannot write {rel}: {e}"))?;
        Ok(json!({"path": rel, "bytes": content.len()}))
    }
}

/// Resolves `rel` inside `root`, refusing absolute paths and `..`.
fn inside(root: &Path, rel: &str) -> Result<PathBuf, String> {
    let rel_path = Path::new(rel);
    if rel.is_empty()
        || !rel_path
            .components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
    {
        return Err(format!(
            "`{rel}` must be a relative path inside the workspace, without `..`"
        ));
    }
    Ok(root.join(rel_path))
}

fn host_of(url: &str) -> Option<String> {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))?;
    let authority = rest.split(['/', '?', '#']).next()?;
    let host = authority.rsplit('@').next()?.split(':').next()?;
    (!host.is_empty()).then(|| host.to_ascii_lowercase())
}

fn cut(text: &str, max: usize) -> (String, bool) {
    if text.chars().count() > max {
        (text.chars().take(max).collect(), true)
    } else {
        (text.to_owned(), false)
    }
}

/// Very small HTML-to-text: drops scripts, styles and tags, decodes a few
/// entities and collapses blank space. Good enough for a model to read.
pub fn html_to_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len() / 3);
    let lower = html.to_ascii_lowercase();
    let bytes = html.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'<' {
            for skip in ["script", "style", "noscript", "svg"] {
                if lower[i + 1..].starts_with(skip) {
                    let close = format!("</{skip}");
                    i = lower[i..].find(&close).map_or(bytes.len(), |p| i + p);
                    break;
                }
            }
            let end = lower[i..].find('>').map_or(bytes.len(), |p| i + p + 1);
            let tag = &lower[i..end];
            if [
                "<br", "<p", "</p", "<div", "</div", "<li", "<tr", "<h1", "<h2", "<h3", "</h",
            ]
            .iter()
            .any(|t| tag.starts_with(t))
            {
                out.push('\n');
            } else {
                out.push(' ');
            }
            i = end;
        } else {
            let next = lower[i..].find('<').map_or(bytes.len(), |p| i + p);
            out.push_str(&html[i..next]);
            i = next;
        }
    }
    let decoded = out
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'");
    let mut lines = Vec::new();
    for line in decoded.lines() {
        let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
        if !line.is_empty() {
            lines.push(line);
        }
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx() -> StepContext {
        StepContext {
            step: 1,
            idempotency_key: "k".into(),
            resumed: false,
        }
    }

    #[test]
    fn files_stay_inside_the_workspace() {
        let dir = tempfile::tempdir().unwrap();
        let write = FileWrite {
            workspace: dir.path().into(),
        };
        let read = FileRead {
            workspace: dir.path().into(),
        };
        write
            .call(&ctx(), &json!({"path": "out/report.md", "content": "hi"}))
            .unwrap();
        let got = read
            .call(&ctx(), &json!({"path": "out/report.md"}))
            .unwrap();
        assert_eq!(got["content"], "hi");
        for bad in ["../x", "/etc/passwd", "a/../../b", ""] {
            assert!(read.call(&ctx(), &json!({"path": bad})).is_err(), "{bad}");
        }
    }

    #[test]
    fn web_fetch_checks_scheme_and_allowed_domains() {
        let tool = WebFetch {
            egress: Some(EgressPolicy::allow(["example.com"])),
        };
        let err = tool
            .call(&ctx(), &json!({"url": "file:///etc/passwd"}))
            .unwrap_err();
        assert!(err.contains("http"));
        let err = tool
            .call(&ctx(), &json!({"url": "https://evil.test/x"}))
            .unwrap_err();
        assert!(err.contains("not in this agent's allowed domains"));
        assert_eq!(
            host_of("https://user@Api.Example.com:8443/p?q").as_deref(),
            Some("api.example.com")
        );
    }

    #[test]
    fn html_becomes_readable_text() {
        let html = "<html><head><style>p{}</style><script>alert(1)</script></head>\
                    <body><h1>Prices</h1><p>Acme &amp; Co: <b>$107</b></p></body></html>";
        assert_eq!(html_to_text(html), "Prices\nAcme & Co: $107");
    }
}
