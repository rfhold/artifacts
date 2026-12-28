use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use futures::{Stream, StreamExt};
use reqwest::{Method, RequestBuilder, Response, header::HeaderValue};
use rmcp::model::RequestMetaObject;
use std::pin::Pin;

pub(super) type Frames = Pin<Box<dyn Stream<Item = Result<Value, Status>> + Send>>;

pub(super) struct Peer {
    http: reqwest::Client,
    url: url::Url,
    token: Option<String>,
    pub grant: crate::oauth::GrantLease,
    session: Option<HeaderValue>,
    pub version: Option<ProtocolVersion>,
}

fn unreachable_peer(_: reqwest::Error) -> Status {
    Status::unavailable("MCP transport failed")
}

fn header(value: &str) -> String {
    if value.trim() != value
        || !value.bytes().all(|b| (32..127).contains(&b))
        || (value.starts_with("=?base64?") && value.ends_with("?="))
    {
        format!("=?base64?{}?=", STANDARD.encode(value))
    } else {
        value.into()
    }
}

fn check(response: &Response) -> Result<(), Status> {
    match response.status().as_u16() {
        200..=299 => Ok(()),
        401 => Err(Status::unauthenticated("Authorize this server again")),
        403 => Err(Status::permission_denied("MCP request denied")),
        429 => Err(Status::resource_exhausted("MCP rate limit exceeded")),
        status => Err(Status::unavailable(format!("MCP returned HTTP {status}"))),
    }
}

fn metadata(params: &mut Value) -> Result<(), Status> {
    let context = RequestMetaObject::with_client_context(
        ProtocolVersion::V_2026_07_28,
        identity(),
        client_capabilities(true),
    );
    params
        .as_object_mut()
        .and_then(|p| {
            p.entry("_meta")
                .or_insert_with(|| json!({}))
                .as_object_mut()
        })
        .ok_or_else(|| Status::invalid_argument("Expected MCP params and _meta objects"))?
        .extend(context.0.0);
    Ok(())
}

impl Peer {
    pub async fn new(oauth: &Service, id: &str) -> Result<Self, Status> {
        let (url, token, grant) = oauth.credentials(id).await?;
        Ok(Self {
            url,
            token,
            grant,
            http: oauth.mcp_http.clone(),
            version: Some(ProtocolVersion::V_2026_07_28),
            session: None,
        })
    }

    pub fn modern(&self) -> bool {
        self.version.as_ref() == Some(&ProtocolVersion::V_2026_07_28)
    }

    fn request(&self, method: Method) -> RequestBuilder {
        let mut request = self.http.request(method, self.url.clone());
        if let Some(token) = &self.token {
            request = request.bearer_auth(token);
        }
        if let Some(session) = &self.session {
            request = request.header("mcp-session-id", session.clone());
        }
        if let Some(version) = &self.version {
            request = request.header("mcp-protocol-version", version.as_str());
        }
        request
    }

    fn post(
        &self,
        method: &str,
        mut params: Value,
        id: Option<&str>,
    ) -> Result<RequestBuilder, Status> {
        let mut request = self
            .request(Method::POST)
            .header("accept", "application/json, text/event-stream");
        if self.modern() {
            if id.is_some() {
                metadata(&mut params)?;
            }
            request = request.header("mcp-method", method);
            let name = match method {
                "events/stream" | "tools/call" | "prompts/get" => params["name"].as_str(),
                "resources/read" => params["uri"].as_str(),
                _ => None,
            };
            if let Some(name) = name {
                request = request.header("mcp-name", header(name));
            }
        }
        let mut body = json!({"jsonrpc":"2.0","method":method});
        body["params"] = params;
        if let Some(id) = id {
            body["id"] = id.into();
        }
        Ok(request.json(&body))
    }

    pub async fn start(&mut self, method: &str, params: Value, id: &str) -> Result<Frames, Status> {
        self.grant.check().await?;
        let response = self
            .post(method, params, Some(id))?
            .send()
            .await
            .map_err(unreachable_peer)?;
        if method == "server/discover" && matches!(response.status().as_u16(), 400 | 404 | 405) {
            return Err(legacy());
        }
        check(&response)?;
        if method == "initialize" {
            self.session = response.headers().get("mcp-session-id").cloned();
        }
        Ok(decode(response))
    }

    pub async fn initialized(&self) -> Result<(), Status> {
        self.grant.check().await?;
        check(
            &self
                .post("notifications/initialized", json!({}), None)?
                .send()
                .await
                .map_err(unreachable_peer)?,
        )
    }

    pub async fn listen(&self) -> Result<Frames, Status> {
        self.grant.check().await?;
        let response = self
            .request(Method::GET)
            .header("accept", "text/event-stream")
            .send()
            .await
            .map_err(unreachable_peer)?;
        check(&response)?;
        Ok(decode(response))
    }

    pub fn cancellation(&self, id: &str) -> Result<Cleanup, Status> {
        Ok(Cleanup(
            Some(self.post("notifications/cancelled", json!({"requestId":id}), None)?),
            self.grant.clone(),
        ))
    }
}

// Dropping the response closes the HTTP stream immediately. Signal cancellation
// separately for servers that do not observe disconnects until their next send.
pub(super) struct Cleanup(pub Option<RequestBuilder>, crate::oauth::GrantLease);

impl Drop for Cleanup {
    fn drop(&mut self) {
        if let Some(request) = self.0.take()
            && let Ok(runtime) = tokio::runtime::Handle::try_current()
        {
            let grant = self.1.clone();
            runtime.spawn(async move {
                if grant.check().await.is_ok() {
                    let _ = request.timeout(Duration::from_secs(3)).send().await;
                }
            });
        }
    }
}

impl Drop for Peer {
    fn drop(&mut self) {
        if self.session.is_some() {
            drop(Cleanup(
                Some(self.request(Method::DELETE)),
                self.grant.clone(),
            ));
        }
    }
}

fn frame(bytes: &[u8]) -> Result<Value, Status> {
    let value: Value = serde_json::from_slice(bytes).map_err(|_| invalid())?;
    if value["jsonrpc"] != "2.0" {
        return Err(invalid());
    }
    Ok(value)
}

#[derive(Default)]
struct Sse {
    line: Vec<u8>,
    data: Vec<u8>,
    cr: bool,
}

impl Sse {
    fn push(&mut self, b: u8) -> Result<Option<Value>, Status> {
        if std::mem::replace(&mut self.cr, b == b'\r') && b == b'\n' {
            return Ok(None);
        }
        if !matches!(b, b'\n' | b'\r') {
            if self.data.len() + self.line.len() >= crate::MCP_RESPONSE_LIMIT {
                return Err(oversize());
            }
            self.line.push(b);
        } else if self.line.is_empty() {
            if !self.data.is_empty() {
                let message = frame(&self.data)?;
                self.data.clear();
                return Ok(Some(message));
            }
        } else {
            if let Some(value) = self.line.strip_prefix(b"data:") {
                let value = value.strip_prefix(b" ").unwrap_or(value);
                if !self.data.is_empty() {
                    self.data.push(b'\n');
                }
                self.data.extend_from_slice(value);
            }
            self.line.clear();
        }
        Ok(None)
    }
}

fn oversize() -> Status {
    Status::resource_exhausted("MCP message too large")
}

fn decode(response: Response) -> Frames {
    let sse = response
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.split(';').next())
        .is_some_and(|s| s.trim().eq_ignore_ascii_case("text/event-stream"));
    Box::pin(async_stream::try_stream! {
        let mut chunks = response.bytes_stream();
        let mut events = Sse::default();
        let mut body = Vec::new();
        while let Some(chunk) = chunks.next().await {
            let chunk = chunk.map_err(unreachable_peer)?;
            if sse {
                for &byte in &chunk {
                    if let Some(message) = events.push(byte)? { yield message; }
                }
            } else {
                if body.len()+chunk.len() > crate::MCP_RESPONSE_LIMIT { Err(oversize())?; }
                body.extend_from_slice(&chunk);
            }
        }
        if !sse { yield frame(&body)?; }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sse_multiline_comments_and_large_integer() {
        let mut sse = Sse::default();
        let input = b": ping\r\n\r\ndata: {\"jsonrpc\":\"2.0\",\r\ndata: \"id\":123456789012345678901234}\r\n\r\n";
        let entries: Vec<_> = input.iter().filter_map(|&b| sse.push(b).unwrap()).collect();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0]["id"].to_string(), "123456789012345678901234");
    }

    #[test]
    fn modern_events_keep_null_and_opaque_fields() {
        let mut params = json!({"_meta":{"progressToken":42},"cursor":null,"maxAgeMs":0});
        metadata(&mut params).unwrap();
        assert_eq!(params.get("cursor"), Some(&Value::Null));
        assert_eq!(params["_meta"]["progressToken"], 42);
        assert_eq!(
            params["_meta"]["io.modelcontextprotocol/clientCapabilities"]["extensions"]["io.modelcontextprotocol/events"],
            json!({})
        );
        assert_eq!(
            params["_meta"]["io.modelcontextprotocol/clientCapabilities"]["extensions"]
                [SKILLS_EXTENSION_ID],
            json!({})
        );
        assert_eq!(header("\r\n"), "=?base64?DQo=?=");
    }
}
