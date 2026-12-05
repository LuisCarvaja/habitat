//! A small Chrome DevTools Protocol (CDP) client.
//!
//! Every browser Habitat drives speaks CDP: Lightpanda inside the VM,
//! Chromium, and hosted browsers such as Kernel or Browserbase. This client
//! opens one page and offers what the browser tools need: navigate, wait for
//! the page, and evaluate JavaScript in it.
//!
//! The connection is a WebSocket (`ws://` or `wss://`) over a stream the
//! caller provides: a socket into the VM, a direct connection, or a tunnel
//! through the broker.

use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message, WebSocket};

/// What went wrong talking to a browser.
#[derive(Debug, thiserror::Error)]
pub enum CdpError {
    /// The connection failed or closed.
    #[error("browser connection: {0}")]
    Connection(String),
    /// The browser answered with an error.
    #[error("the browser refused `{method}`: {message}")]
    Refused {
        /// The CDP method.
        method: String,
        /// Its error message.
        message: String,
    },
    /// No answer in time.
    #[error("the browser did not answer `{0}` in time")]
    Timeout(String),
}

/// A stream a WebSocket can run over.
pub trait Transport: Read + Write + Send {}
impl<T: Read + Write + Send> Transport for T {}

/// A connection to one page of a browser.
pub struct Cdp {
    ws: WebSocket<MaybeTlsStream<Box<dyn Transport>>>,
    next: u64,
    session: Option<String>,
}

const CALL_TIMEOUT: Duration = Duration::from_secs(30);

impl Cdp {
    /// Opens the WebSocket at `url` over `stream`, already connected to the
    /// URL's host (or to a tunnel leading there). `read_timeout` lets the
    /// client notice a silent browser.
    pub fn connect(url: &str, stream: TcpStream) -> Result<Self, CdpError> {
        stream
            .set_read_timeout(Some(Duration::from_millis(500)))
            .map_err(|e| CdpError::Connection(e.to_string()))?;
        let boxed: Box<dyn Transport> = Box::new(stream);
        let (ws, _) = tungstenite::client_tls_with_config(url, boxed, None, None)
            .map_err(|e| CdpError::Connection(e.to_string()))?;
        Ok(Self {
            ws,
            next: 1,
            session: None,
        })
    }

    /// Sends `method` and waits for its result, ignoring events meanwhile.
    pub fn call(&mut self, method: &str, params: Value) -> Result<Value, CdpError> {
        let id = self.next;
        self.next += 1;
        let mut message = json!({"id": id, "method": method, "params": params});
        if let Some(session) = &self.session {
            message["sessionId"] = json!(session);
        }
        self.ws
            .send(Message::text(message.to_string()))
            .map_err(|e| CdpError::Connection(e.to_string()))?;
        let deadline = Instant::now() + CALL_TIMEOUT;
        loop {
            if Instant::now() > deadline {
                return Err(CdpError::Timeout(method.to_owned()));
            }
            let message = match self.ws.read() {
                Ok(message) => message,
                Err(tungstenite::Error::Io(e))
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    continue;
                }
                Err(e) => return Err(CdpError::Connection(e.to_string())),
            };
            let Message::Text(text) = message else {
                continue;
            };
            let Ok(value) = serde_json::from_str::<Value>(text.as_str()) else {
                continue;
            };
            if value["id"].as_u64() != Some(id) {
                continue;
            }
            if let Some(error) = value.get("error") {
                return Err(CdpError::Refused {
                    method: method.to_owned(),
                    message: error["message"].as_str().unwrap_or("error").to_owned(),
                });
            }
            return Ok(value["result"].clone());
        }
    }

    /// Opens a fresh page and attaches to it; later calls go to that page.
    pub fn open_page(&mut self) -> Result<(), CdpError> {
        self.session = None;
        let target = self.call("Target.createTarget", json!({"url": "about:blank"}))?;
        let target_id = target["targetId"]
            .as_str()
            .ok_or_else(|| CdpError::Connection("no target id".into()))?
            .to_owned();
        let attached = self.call(
            "Target.attachToTarget",
            json!({"targetId": target_id, "flatten": true}),
        )?;
        self.session = Some(
            attached["sessionId"]
                .as_str()
                .ok_or_else(|| CdpError::Connection("no session id".into()))?
                .to_owned(),
        );
        self.call("Page.enable", json!({}))?;
        self.call("Runtime.enable", json!({}))?;
        Ok(())
    }

    /// Evaluates a JavaScript expression in the page and returns its value.
    pub fn eval(&mut self, expression: &str) -> Result<Value, CdpError> {
        let result = self.call(
            "Runtime.evaluate",
            json!({"expression": expression, "returnByValue": true, "awaitPromise": true}),
        )?;
        if let Some(exception) = result.get("exceptionDetails") {
            return Err(CdpError::Refused {
                method: "Runtime.evaluate".into(),
                message: exception["exception"]["description"]
                    .as_str()
                    .or_else(|| exception["text"].as_str())
                    .unwrap_or("script error")
                    .to_owned(),
            });
        }
        Ok(result["result"]["value"].clone())
    }

    /// Navigates to `url` and waits until the page has loaded (at most
    /// `wait`), then a moment more for scripts that fill it in.
    pub fn navigate(&mut self, url: &str, wait: Duration) -> Result<(), CdpError> {
        let result = self.call("Page.navigate", json!({"url": url}))?;
        if let Some(error) = result["errorText"].as_str().filter(|e| !e.is_empty()) {
            return Err(CdpError::Refused {
                method: "Page.navigate".into(),
                message: error.to_owned(),
            });
        }
        self.settle(wait)
    }

    /// Waits until `document.readyState` is `complete` (at most `wait`).
    pub fn settle(&mut self, wait: Duration) -> Result<(), CdpError> {
        let deadline = Instant::now() + wait;
        while Instant::now() < deadline {
            if self.eval("document.readyState")?.as_str() == Some("complete") {
                std::thread::sleep(Duration::from_millis(300));
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    /// A fake browser: answers the calls the client makes.
    fn fake_browser() -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut ws = tungstenite::accept(stream).unwrap();
            loop {
                let Ok(Message::Text(text)) = ws.read() else {
                    break;
                };
                let request: Value = serde_json::from_str(text.as_str()).unwrap();
                let id = request["id"].clone();
                // An event first, which the client must skip.
                ws.send(Message::text(
                    json!({"method": "Page.loadEventFired", "params": {}}).to_string(),
                ))
                .unwrap();
                let result = match request["method"].as_str().unwrap() {
                    "Target.createTarget" => json!({"targetId": "T1"}),
                    "Target.attachToTarget" => json!({"sessionId": "S1"}),
                    "Runtime.evaluate" => {
                        assert_eq!(request["sessionId"], "S1", "calls go to the page");
                        let expr = request["params"]["expression"].as_str().unwrap();
                        if expr == "document.readyState" {
                            json!({"result": {"value": "complete"}})
                        } else if expr == "boom" {
                            ws.send(Message::text(json!({"id": id, "result": {"exceptionDetails": {"text": "ReferenceError: boom"}}}).to_string())).unwrap();
                            continue;
                        } else {
                            json!({"result": {"value": "<h1>Hello</h1>"}})
                        }
                    }
                    "Page.navigate" if request["params"]["url"] == "https://bad.test/" => {
                        json!({"errorText": "net::ERR_NAME_NOT_RESOLVED"})
                    }
                    _ => json!({}),
                };
                ws.send(Message::text(
                    json!({"id": id, "result": result}).to_string(),
                ))
                .unwrap();
            }
        });
        port
    }

    #[test]
    fn drives_a_page_over_cdp() {
        let port = fake_browser();
        let stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let mut cdp = Cdp::connect(&format!("ws://127.0.0.1:{port}/"), stream).unwrap();
        cdp.open_page().unwrap();
        cdp.navigate("https://example.com/", Duration::from_secs(5))
            .unwrap();
        assert_eq!(
            cdp.eval("document.documentElement.outerHTML").unwrap(),
            "<h1>Hello</h1>"
        );
        let err = cdp.eval("boom").unwrap_err();
        assert!(err.to_string().contains("ReferenceError"), "{err}");
        let err = cdp
            .navigate("https://bad.test/", Duration::from_secs(1))
            .unwrap_err();
        assert!(err.to_string().contains("ERR_NAME_NOT_RESOLVED"), "{err}");
    }
}
