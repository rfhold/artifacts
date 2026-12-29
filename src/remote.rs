mod transport;

use crate::{bridge::Messages, oauth::Service};
use futures::StreamExt;
use rmcp::model::{
    ClientCapabilities, Implementation, InitializeRequestParams, ProtocolVersion,
    SKILLS_EXTENSION_ID, SubscriptionFilter,
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};
use tonic::{Code, Status};
use transport::Peer;
use uuid::Uuid;

type Key = (Uuid, String, String, Option<Uuid>);

/// What each connected server last said it can do, so a call does not have to ask first.
#[derive(Clone, Default)]
pub(crate) struct Known(Arc<Mutex<HashMap<Key, (Instant, Value)>>>);

impl Known {
    const FRESH: Duration = Duration::from_secs(300);

    fn get(&self, key: &Key) -> Option<Value> {
        let known = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        known
            .get(key)
            .filter(|(at, _)| at.elapsed() < Self::FRESH)
            .map(|(_, info)| info.clone())
    }

    fn put(&self, key: Key, info: &Value) {
        let mut known = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        known.retain(|_, (at, _)| at.elapsed() < Self::FRESH);
        known.insert(key, (Instant::now(), info.clone()));
    }

    fn forget(&self, key: &Key) {
        let mut known = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        known.remove(key);
    }
}

fn identity() -> Implementation {
    Implementation::new("artifacts", env!("CARGO_PKG_VERSION"))
}

fn client_capabilities(modern: bool) -> ClientCapabilities {
    let mut capabilities = ClientCapabilities::default();
    let extensions = capabilities.extensions.get_or_insert_default();
    extensions.insert(SKILLS_EXTENSION_ID.into(), Default::default());
    if modern {
        extensions.insert("io.modelcontextprotocol/events".into(), Default::default());
    }
    capabilities
}

fn check_extension(method: &str, info: &Value) -> Result<(), Status> {
    let caps = &info["capabilities"];
    if matches!(method, "skills/list" | "skills/get")
        && !caps["extensions"][SKILLS_EXTENSION_ID].is_object()
        && !caps["skills"].is_object()
    {
        return Err(Status::unimplemented("CAPABILITY_UNAVAILABLE"));
    }
    Ok(())
}

fn check_skill_result(method: &str, uri: &str, value: &Value) -> Result<(), Status> {
    match method {
        "skills/get" if value["skill"]["uri"] != uri => Err(invalid()),
        "resources/read" if uri.starts_with("skill://") => {
            let files = value["contents"].as_array().ok_or_else(invalid)?;
            if files.len() != 1 || files[0]["uri"] != uri {
                return Err(invalid());
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn invalid() -> Status {
    Status::data_loss("Invalid MCP response")
}

fn legacy() -> Status {
    Status::unimplemented("Server does not support discovery")
}

fn closed() -> Status {
    Status::unavailable("MCP stream ended without a response")
}

fn result(mut message: Value, id: &str, discover: bool) -> Result<Value, Status> {
    if let Some(code) = message["error"]["code"].as_i64() {
        if discover
            && (message["id"] == id || message["id"].is_null())
            && matches!(code, -32601 | -32600 | -32000 | -32002)
        {
            return Err(legacy());
        }
        if message["id"] != id {
            return Err(invalid());
        }
        let status = match code {
            -32601 => Code::Unimplemented,
            -32602 | -32600 => Code::InvalidArgument,
            -32002 => Code::NotFound,
            _ => Code::FailedPrecondition,
        };
        return Err(Status::new(status, format!("MCP request failed ({code})")));
    }
    if message["id"] != id || message.get("result").is_none() {
        return Err(invalid());
    }
    Ok(message["result"].take())
}

async fn timed<T>(
    seconds: u64,
    task: impl Future<Output = Result<T, Status>>,
) -> Result<T, Status> {
    tokio::time::timeout(Duration::from_secs(seconds), task)
        .await
        .map_err(|_| Status::deadline_exceeded("MCP request timed out"))?
}

impl Peer {
    async fn unary(&mut self, method: &str, params: Value) -> Result<Value, Status> {
        let id = Uuid::new_v4().to_string();
        let mut messages = self.start(method, params, &id).await?;
        while let Some(message) = messages.next().await {
            let message = message?;
            if message.get("method").is_none() {
                self.grant.check().await?;
                return result(message, &id, method == "server/discover");
            }
        }
        Err(closed())
    }

    // Negotiate before dispatch. Never replay a user request after a failed POST.
    async fn discover(&mut self, params: Value) -> Result<Value, Status> {
        match self.unary("server/discover", params).await {
            Err(status) if status.code() == Code::Unimplemented => (),
            Ok(info) => {
                if !info["capabilities"].is_object() {
                    return Err(invalid());
                }
                if let Some(versions) = info["supportedVersions"].as_array()
                    && !versions
                        .iter()
                        .any(|v| v == ProtocolVersion::V_2026_07_28.as_str())
                {
                    return Err(Status::failed_precondition("Unsupported MCP version"));
                }
                return Ok(info);
            }
            Err(status) => return Err(status),
        }
        self.version = None;
        let init = InitializeRequestParams::new(client_capabilities(false), identity())
            .with_protocol_version(ProtocolVersion::V_2025_11_25);
        let mut info = self.unary("initialize", json!(init)).await?;
        let version = match info["protocolVersion"].as_str() {
            Some("2025-11-25") => ProtocolVersion::V_2025_11_25,
            Some("2025-06-18") => ProtocolVersion::V_2025_06_18,
            Some("2025-03-26") => ProtocolVersion::V_2025_03_26,
            Some("2024-11-05") => ProtocolVersion::V_2024_11_05,
            _ => {
                return Err(Status::failed_precondition(
                    "Unsupported legacy MCP version",
                ));
            }
        };
        info["supportedVersions"] = json!([version]);
        self.version = Some(version);
        self.initialized().await?;
        Ok(info)
    }

    // A legacy server needs its own session each time, so only modern answers are kept.
    async fn negotiate(&mut self, known: &Known) -> Result<Value, Status> {
        let key = self.grant.key();
        if let Some(info) = known.get(&key) {
            return Ok(info);
        }
        let info = timed(15, self.discover(json!({}))).await?;
        if self.modern() {
            known.put(key, &info);
        }
        Ok(info)
    }
}

pub async fn call(
    oauth: &Service,
    id: &str,
    method: &str,
    params: Value,
    lease: crate::launch::Lease<'_>,
) -> Result<Value, Status> {
    if !matches!(
        method,
        "server/discover"
            | "tools/list"
            | "tools/call"
            | "resources/list"
            | "resources/templates/list"
            | "resources/read"
            | "prompts/list"
            | "prompts/get"
            | "skills/list"
            | "skills/get"
            | "completion/complete"
            | "ping"
            | "events/list"
    ) {
        return Err(Status::unimplemented("Unknown MCP operation"));
    }
    let mut peer = Peer::new(oauth, id).await?;
    if method == "server/discover" {
        return timed(15, peer.discover(params)).await;
    }
    let info = peer.negotiate(&oauth.known).await?;
    check_extension(method, &info)?;
    lease.check().await?;
    let uri = params["uri"].as_str().map(str::to_owned);
    // The server may have been replaced, so ask again before the next request. This one is not repeated.
    let result = timed(120, peer.unary(method, params))
        .await
        .inspect_err(|_| oauth.known.forget(&peer.grant.key()))?;
    if let Some(uri) = uri {
        check_skill_result(method, &uri, &result)?;
    }
    Ok(result)
}

fn accepts(filter: &SubscriptionFilter, method: &str, params: &Value) -> bool {
    match method {
        "notifications/subscriptions/acknowledged" | "notifications/subscriptions/active" => true,
        "notifications/tools/list_changed" => filter.tools_list_changed == Some(true),
        "notifications/prompts/list_changed" => filter.prompts_list_changed == Some(true),
        "notifications/resources/list_changed" => filter.resources_list_changed == Some(true),
        "notifications/resources/updated" => filter
            .resource_subscriptions
            .as_ref()
            .is_some_and(|uris| uris.iter().any(|uri| params["uri"] == uri.as_str())),
        _ => false,
    }
}

async fn legacy_listen(
    peer: &mut Peer,
    filter: &mut SubscriptionFilter,
    info: &Value,
    lease: crate::launch::Lease<'_>,
) -> Result<transport::Frames, Status> {
    let capabilities = &info["capabilities"];
    let mut available = SubscriptionFilter::new();
    available.tools_list_changed = capabilities["tools"]["listChanged"].as_bool();
    available.resources_list_changed = capabilities["resources"]["listChanged"].as_bool();
    available.prompts_list_changed = capabilities["prompts"]["listChanged"].as_bool();
    if capabilities["resources"]["subscribe"] == true {
        available.resource_subscriptions = filter.resource_subscriptions.clone();
    }
    *filter = filter.intersection(&available);
    let frames = peer.listen().await?;
    for uri in filter.resource_subscriptions.iter().flatten() {
        lease.check().await?;
        peer.unary("resources/subscribe", json!({"uri":uri}))
            .await?;
    }
    Ok(frames)
}

pub async fn stream(
    oauth: &Service,
    id: &str,
    method: &str,
    params: Value,
    lease: crate::launch::Lease<'_>,
) -> Result<Messages, Status> {
    let mut filter: Option<SubscriptionFilter> = match method {
        "subscriptions/listen" => Some(
            serde_json::from_value(params["notifications"].clone())
                .map_err(|_| Status::invalid_argument("Invalid subscription filter"))?,
        ),
        "events/stream" => None,
        _ => return Err(Status::unimplemented("Unknown MCP stream")),
    };
    let mut peer = Peer::new(oauth, id).await?;
    let info = peer.negotiate(&oauth.known).await?;
    lease.check().await?;
    let id = Uuid::new_v4().to_string();
    let mut cancellation = None;
    let mut acknowledged = None;
    let mut frames = if !peer.modern()
        && let Some(filter) = filter.as_mut()
    {
        let frames = timed(20, legacy_listen(&mut peer, filter, &info, lease)).await?;
        acknowledged = Some(json!({"notifications":filter}).to_string());
        frames
    } else {
        cancellation = Some(peer.cancellation(&id)?);
        timed(20, peer.start(method, params, &id))
            .await
            .inspect_err(|_| oauth.known.forget(&peer.grant.key()))?
    };
    Ok(Box::pin(async_stream::try_stream! {
        if let Some(params)=acknowledged {
            peer.grant.check().await?;
            yield ("notifications/subscriptions/acknowledged".into(),params);
        }
        while let Some(frame) = frames.next().await {
            let message = frame?;
            peer.grant.check().await?;
            let Some(method) = message["method"].as_str() else {
                if let Some(cleanup) = &mut cancellation { cleanup.0 = None; }
                result(message,&id,false)?;
                return;
            };
            if message.get("id").is_some() { continue; }
            let params = &message["params"];
            if let Some(origin) = params["_meta"].get("io.modelcontextprotocol/subscriptionId")
                && origin != &id { Err(invalid())?; }
            if let Some(filter) = &filter {
                if !accepts(filter,method,params) { continue; }
            } else if !method.starts_with("notifications/events/") { continue; }
            let terminated = method=="notifications/events/terminated";
            if terminated { drop(cancellation.take()); }
            yield (method.into(),params.to_string());
            if terminated { return; }
        }
        Err(closed())?;
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skills_require_negotiation_before_dispatch() {
        let legacy = json!({"capabilities":{"prompts":{}}});
        let modern = json!({"capabilities":{"extensions":{(SKILLS_EXTENSION_ID):{}}}});
        for method in ["skills/list", "skills/get"] {
            assert_eq!(
                check_extension(method, &legacy).unwrap_err().code(),
                Code::Unimplemented
            );
            assert!(check_extension(method, &modern).is_ok());
        }
        assert!(check_extension("prompts/get", &legacy).is_ok());
        assert_eq!(
            json!(client_capabilities(false))["extensions"],
            json!({(SKILLS_EXTENSION_ID):{}})
        );
    }

    #[test]
    fn remote_skill_results_must_match_the_requested_uri() {
        let uri = "skill://tasks/SKILL.md";
        let skill = json!({"skill":{"uri":uri}});
        let file = json!({"contents":[{"uri":uri,"text":"Tasks"}]});
        for (method, value) in [("skills/get", skill), ("resources/read", file)] {
            assert!(check_skill_result(method, uri, &value).is_ok());
            assert!(check_skill_result(method, "skill://other/SKILL.md", &value).is_err());
        }
        assert!(
            check_skill_result(
                "resources/read",
                uri,
                &json!({"contents":[{"uri":uri},{"uri":"skill://other/SKILL.md"}]})
            )
            .is_err()
        );
    }

    #[test]
    fn tool_failures_are_results_and_protocol_errors_are_redacted() {
        let value = json!({"isError":true,"structuredContent":[false, null],"future":1});
        assert_eq!(
            result(json!({"id":"r","result":value}), "r", false).unwrap(),
            value
        );
        let error = json!({"id":"r","error":{"code":-32602,"message":"sensitive"}});
        let status = result(error, "r", false).unwrap_err();
        assert_eq!(status.code(), Code::InvalidArgument);
        assert!(!status.message().contains("sensitive"));
    }

    #[test]
    fn what_a_server_can_do_is_kept_per_authorization() {
        let known = Known::default();
        let key = |actor: &str, grant| (Uuid::nil(), actor.into(), "https://a/mcp".into(), grant);
        let (mine, info) = (key("alice", Some(Uuid::nil())), json!({"capabilities":{}}));
        known.put(mine.clone(), &info);
        assert_eq!(known.get(&mine), Some(info));
        assert_eq!(known.get(&key("bob", Some(Uuid::nil()))), None);
        assert_eq!(known.get(&key("alice", Some(Uuid::new_v4()))), None);
        known.forget(&mine);
        assert_eq!(known.get(&mine), None);
    }

    #[test]
    fn only_requested_resources_reach_listener() {
        let filter =
            serde_json::from_value(json!({"resourceSubscriptions":["file:///a"]})).unwrap();
        let method = "notifications/resources/updated";
        assert!(accepts(&filter, method, &json!({"uri":"file:///a"})));
        assert!(!accepts(&filter, method, &json!({"uri":"file:///b"})));
        assert!(!accepts(
            &filter,
            "notifications/tools/list_changed",
            &json!({})
        ));
    }
}
