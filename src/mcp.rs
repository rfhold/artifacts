use crate::{Storage, access::as_actor, authorization::bearer, catalog, sessions};
use axum::http::request::Parts;
use futures::StreamExt;
use rmcp::{
    ErrorData, ServerHandler,
    model::*,
    service::{RequestContext, RoleServer, SubscriptionContext},
    transport::streamable_http_server::{
        StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
    },
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::time::Duration;

mod management;
mod scope;
pub(crate) mod skills;

#[derive(PartialEq)]
struct Agent {
    actor: String,
    scopes: Vec<String>,
}

fn denied() -> ErrorData {
    ErrorData::new(ErrorCode(-32003), "Access denied", None)
}

impl Agent {
    async fn authenticate(
        storage: &Storage,
        ctx: &RequestContext<RoleServer>,
    ) -> Result<Self, ErrorData> {
        let parts = ctx.extensions.get::<Parts>().ok_or_else(denied)?;
        let (actor, scopes) = bearer(&storage.db, &parts.headers)
            .await
            .map_err(|_| denied())?;
        if actor.is_empty() || actor == "public" {
            return Err(denied());
        }
        Ok(Self { actor, scopes })
    }

    async fn recheck(
        &self,
        storage: &Storage,
        ctx: &RequestContext<RoleServer>,
    ) -> Result<(), ErrorData> {
        if *self != Self::authenticate(storage, ctx).await? {
            return Err(denied());
        }
        Ok(())
    }

    fn allows(&self, scope: Option<&str>) -> bool {
        scope.is_some_and(|required| self.scopes.iter().any(|s| s == required))
    }

    fn authorize(&self, method: &str, params: &Value) -> Result<(), ErrorData> {
        let required = match method {
            "tools/list" | "resources/list" | "resources/templates/list" => return Ok(()),
            "tools/call" => params["name"].as_str().and_then(scope::tool),
            "resources/read" => params["uri"].as_str().and_then(scope::resource),
            "events/stream" if params["name"] == sessions::EVENT => Some("artifacts:read"),
            "events/list" | "events/stream" => Some("stores:read"),
            _ => None,
        };
        self.allows(required).then_some(()).ok_or_else(denied)
    }

    fn filter(&self, method: &str, result: &mut Value) {
        let (key, field, required): (_, _, fn(&str) -> Option<&'static str>) = match method {
            "tools/list" => ("tools", "name", scope::tool),
            "resources/list" => ("resources", "uri", scope::resource),
            "resources/templates/list" => ("resourceTemplates", "uriTemplate", scope::resource),
            _ => return,
        };
        if let Some(entries) = result[key].as_array_mut() {
            entries.retain(|item| self.allows(item[field].as_str().and_then(required)));
        }
    }
}

#[derive(Clone)]
pub struct Artifacts {
    storage: Storage,
}

pub fn service(storage: Storage) -> StreamableHttpService<Artifacts, LocalSessionManager> {
    let server = Artifacts { storage };
    let mut config = StreamableHttpServerConfig::default();
    if let Ok(host) = std::env::var("MCP_HOST") {
        config.allowed_hosts.push(host);
    }
    StreamableHttpService::new(
        move || Ok(server.clone()),
        Default::default(),
        config
            .with_legacy_session_mode(false)
            .with_json_response(true),
    )
}

fn error(status: tonic::Status) -> ErrorData {
    let message = status.message().to_owned();
    match status.code() {
        tonic::Code::NotFound => ErrorData::new(ErrorCode(-32002), message, None),
        tonic::Code::InvalidArgument => ErrorData::invalid_params(message, None),
        tonic::Code::Unimplemented => ErrorData::new(ErrorCode::METHOD_NOT_FOUND, message, None),
        _ => ErrorData::internal_error(message, None),
    }
}

impl Artifacts {
    async fn dispatch<T: DeserializeOwned>(
        &self,
        context: &RequestContext<RoleServer>,
        method: &str,
        params: Value,
    ) -> Result<T, ErrorData> {
        let agent = Agent::authenticate(&self.storage, context).await?;
        agent.authorize(method, &params)?;
        let mut value = as_actor(
            agent.actor.clone(),
            management::call(&self.storage, method, params),
        )
        .await
        .map_err(error)?;
        agent.filter(method, &mut value);
        serde_json::from_value(value).map_err(|e| ErrorData::internal_error(e.to_string(), None))
    }

    async fn readable(&self, agent: &Agent, uri: &str) -> bool {
        agent.allows(scope::resource(uri))
            && catalog::call(&self.storage, "resources/read", json!({"uri":uri}))
                .await
                .is_ok()
    }
}

impl ServerHandler for Artifacts {
    fn get_info(&self) -> ServerConfig {
        catalog::info()
    }

    async fn list_skills(
        &self,
        params: Option<PaginatedRequestParams>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<ListSkillsResult, ErrorData> {
        Agent::authenticate(&self.storage, &ctx).await?;
        if params.and_then(|p| p.cursor).is_some() {
            return Err(ErrorData::invalid_params("Unknown skill cursor", None));
        }
        let mut page = ListSkillsResult::with_all_items(skills::catalog().to_vec());
        page.cache_scope = Some(CacheScope::Private);
        page.ttl_ms = Some(0);
        Ok(page)
    }

    async fn get_skill(
        &self,
        params: GetSkillRequestParams,
        ctx: RequestContext<RoleServer>,
    ) -> Result<GetSkillResult, ErrorData> {
        Agent::authenticate(&self.storage, &ctx).await?;
        let skill = skills::catalog()
            .iter()
            .find(|s| s.uri == params.uri)
            .ok_or_else(|| ErrorData::invalid_params("Unknown skill", None))?;
        Ok(GetSkillResult::new(skill.clone())
            .with_cache_scope(CacheScope::Private)
            .with_ttl_ms(0))
    }

    fn get_tool(&self, name: &str) -> Option<Tool> {
        let descriptor = management::tools().iter().find(|t| t["name"] == name)?;
        serde_json::from_value(descriptor.clone()).ok()
    }

    async fn list_tools(
        &self,
        params: Option<PaginatedRequestParams>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        self.dispatch(&ctx, "tools/list", json!(params)).await
    }

    async fn call_tool(
        &self,
        params: CallToolRequestParams,
        ctx: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let mut call = json!(params);
        if let Some(id) = ctx.meta.0.get(management::SESSION) {
            call["_meta"][management::SESSION] = id.clone();
        }
        self.dispatch::<CallToolResult>(&ctx, "tools/call", call)
            .await
            .map(Into::into)
    }

    async fn list_resources(
        &self,
        params: Option<PaginatedRequestParams>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<ListResourcesResult, ErrorData> {
        self.dispatch(&ctx, "resources/list", json!(params)).await
    }

    async fn list_resource_templates(
        &self,
        params: Option<PaginatedRequestParams>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<ListResourceTemplatesResult, ErrorData> {
        self.dispatch(&ctx, "resources/templates/list", json!(params))
            .await
    }

    async fn read_resource(
        &self,
        params: ReadResourceRequestParams,
        ctx: RequestContext<RoleServer>,
    ) -> Result<ReadResourceResponse, ErrorData> {
        if params.uri.starts_with("skill://") {
            Agent::authenticate(&self.storage, &ctx).await?;
            return skills::read(&params.uri).map(Into::into);
        }
        self.dispatch::<ReadResourceResult>(&ctx, "resources/read", json!(params))
            .await
            .map(Into::into)
    }

    async fn on_custom_request(
        &self,
        request: CustomRequest,
        context: RequestContext<RoleServer>,
    ) -> Result<CustomResult, ErrorData> {
        if request.method == "events/stream" {
            let agent = Agent::authenticate(&self.storage, &context).await?;
            let params = request.params.unwrap_or_default();
            agent.authorize("events/stream", &params)?;
            return as_actor(agent.actor.clone(), async {
                let mut stream = if params["name"] == sessions::EVENT {
                    sessions::stream(&self.storage, params).await
                } else {
                    crate::events::stream(&self.storage, params).await
                }
                .map_err(error)?;
                let mut check = tokio::time::interval(Duration::from_secs(15));
                check.tick().await;
                loop {
                    let item = tokio::select! {
                        _ = context.ct.cancelled() => break,
                        _ = check.tick() => {
                            agent.recheck(&self.storage, &context).await?;
                            continue;
                        }
                        item = stream.next() => item,
                    };
                    let Some(item) = item else { break };
                    agent.recheck(&self.storage, &context).await?;
                    let (method, params) = item.map_err(error)?;
                    let mut params: Value = serde_json::from_str(&params).map_err(|_| {
                        ErrorData::internal_error("Invalid event notification", None)
                    })?;
                    crate::events::standard(&mut params);
                    params["_meta"] = json!({"io.modelcontextprotocol/subscriptionId":context.id});
                    let notification = CustomNotification::new(method, Some(params));
                    context
                        .peer
                        .send_notification(ServerNotification::CustomNotification(notification))
                        .await
                        .map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
                }
                Ok(CustomResult::new(json!({})))
            })
            .await;
        }
        if request.method != "events/list" {
            return Err(ErrorData::new(
                ErrorCode::METHOD_NOT_FOUND,
                request.method,
                None,
            ));
        }
        self.dispatch(&context, "events/list", request.params.unwrap_or_default())
            .await
            .map(CustomResult::new)
    }

    fn accepted_subscription_filter(
        &self,
        requested: &SubscriptionFilter,
    ) -> Option<SubscriptionFilter> {
        Some(requested.clone())
    }

    async fn listen(&self, context: SubscriptionContext) -> Result<(), ErrorData> {
        let agent = Agent::authenticate(&self.storage, context.request_context()).await?;
        as_actor(agent.actor.clone(), self.watch(&agent, context)).await
    }
}

impl Artifacts {
    async fn watch(&self, agent: &Agent, context: SubscriptionContext) -> Result<(), ErrorData> {
        let ctx = context.request_context();
        let filter = context.accepted();
        let uris = filter.resource_subscriptions.as_deref().unwrap_or_default();
        let list = filter.resources_list_changed == Some(true);
        if uris.iter().any(|uri| !agent.allows(scope::resource(uri)))
            || (!list && uris.is_empty())
            || (list
                && !["artifacts:read", "connections:read", "stores:read"]
                    .iter()
                    .any(|s| agent.allows(Some(s))))
        {
            return Err(denied());
        }
        // The bridge coalesces changes into list notifications and loses the
        // changed URI. Check the concrete resource before notifying any parent.
        let mut changes = self.storage.changes.subscribe();
        let mut check = tokio::time::interval(Duration::from_secs(15));
        check.tick().await;
        let sink = context.sink();
        loop {
            let changed = tokio::select! {
                _ = context.cancelled() => return Ok(()),
                _ = check.tick() => {
                    agent.recheck(&self.storage, ctx).await?;
                    continue;
                }
                item = changes.recv() => item.map_err(|_| ErrorData::internal_error("Subscription interrupted", None))?,
            };
            if !list && !uris.iter().any(|uri| related(uri, &changed)) {
                continue;
            }
            if !self.readable(agent, &changed).await {
                continue;
            }
            if list {
                agent.recheck(&self.storage, ctx).await?;
                sink.notify_resource_list_changed()
                    .await
                    .map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
            }
            for uri in uris {
                if changed == *uri || (related(uri, &changed) && self.readable(agent, uri).await) {
                    agent.recheck(&self.storage, ctx).await?;
                    sink.notify_resource_updated(uri)
                        .await
                        .map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
                }
            }
        }
    }
}

fn related(a: &str, b: &str) -> bool {
    a == b
        || a.strip_prefix(b).is_some_and(|s| s.starts_with('/'))
        || b.strip_prefix(a).is_some_and(|s| s.starts_with('/'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn discovery_and_execution_share_scope_checks() {
        let agent = Agent {
            actor: "alice".into(),
            scopes: vec!["stores:read".into(), "artifacts:write".into()],
        };
        let storage = Storage {
            changes: tokio::sync::broadcast::channel(8).0,
            db: sqlx::PgPool::connect_lazy("postgres://localhost/artifacts").unwrap(),
            blobs: std::sync::Arc::new(object_store::memory::InMemory::new()),
        };
        let mut tools = management::call(&storage, "tools/list", json!({}))
            .await
            .unwrap();
        agent.filter("tools/list", &mut tools);
        let result: ListToolsResult = serde_json::from_value(tools.clone()).unwrap();
        assert_eq!(json!(result)["resultType"], "complete");
        for tool in management::tools() {
            let name = tool["name"].as_str().unwrap();
            assert!(scope::tool(name).is_some(), "{name} has no scope");
            assert_eq!(
                agent.authorize("tools/call", tool).is_ok(),
                tools["tools"].as_array().unwrap().contains(tool)
            );
        }
        assert!(agent.authorize("events/stream", &json!({})).is_ok());
        assert!(
            agent
                .authorize("resources/read", &json!({"uri":"artifacts://artifacts/a"}))
                .is_err()
        );
        assert!(
            agent
                .authorize("tools/call", &json!({"name":"write_batch"}))
                .is_err()
        );
        let mut templates = json!({"resourceTemplates":[
            {"uriTemplate":"artifacts://connections/{id}"},
            {"uriTemplate":"artifacts://stores/{id}"}
        ]});
        agent.filter("resources/templates/list", &mut templates);
        assert_eq!(
            templates["resourceTemplates"],
            json!([{"uriTemplate":"artifacts://stores/{id}"}])
        );
    }

    #[test]
    fn subscriptions_match_only_path_boundaries() {
        let base = "artifacts://stores/a";
        assert!(related(base, "artifacts://stores/a/objects"));
        assert!(related(base, "artifacts://stores"));
        assert!(!related(base, "artifacts://stores/aa"));
    }
}
