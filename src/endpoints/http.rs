use crate::{access::as_actor, authorization::endpoint_bearer, bridge::Service, identity};
use axum::{
    Router,
    extract::{Request, State},
    http::{HeaderMap, StatusCode, Uri, header, request::Parts},
    middleware::{self, Next},
    response::{IntoResponse, Response},
};
use futures::StreamExt;
use rmcp::{
    ErrorData, ServerHandler,
    model::*,
    service::{RequestContext, RoleServer},
    transport::streamable_http_server::{
        StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
    },
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{
    sync::{Arc, OnceLock},
    time::Duration,
};
use tonic::{Code, Status};
use uuid::Uuid;

type Context = RequestContext<RoleServer>;
type Result<T> = std::result::Result<T, ErrorData>;

pub fn routes(service: Service) -> Router {
    let db = service.0.db.clone();
    let origin = identity::origin();
    let mut config = StreamableHttpServerConfig::default()
        .with_legacy_session_mode(false)
        .with_json_response(true)
        .with_max_request_body_bytes(1024 * 1024)
        .with_allowed_origins([origin.clone()]);
    config
        .allowed_hosts
        .push(origin.split_once("://").unwrap().1.into());
    if let Ok(host) = std::env::var("MCP_HOST") {
        config.allowed_hosts.push(host);
    }
    let transport = StreamableHttpService::<_, LocalSessionManager>::new(
        move || Ok(Endpoint(service.clone())),
        Default::default(),
        config,
    );
    Router::new()
        .route_service("/mcp/{id}", transport)
        .route_layer(middleware::from_fn_with_state(db, authenticate))
}

fn endpoint(uri: &Uri) -> Option<Uuid> {
    let raw = uri.path_and_query()?.as_str().strip_prefix("/mcp/")?;
    Uuid::parse_str(raw).ok().filter(|id| id.to_string() == raw)
}

fn valid_origin(headers: &HeaderMap) -> bool {
    let mut values = headers.get_all(header::ORIGIN).iter();
    values
        .next()
        .is_none_or(|v| v == identity::origin().as_str())
        && values.next().is_none()
}

async fn authenticate(State(db): State<PgPool>, mut request: Request, next: Next) -> Response {
    let Some(id) = endpoint(request.uri()) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if !valid_origin(request.headers()) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let (actor, scopes) = match endpoint_bearer(&db, request.headers(), id).await {
        Ok(grant) => grant,
        Err(response) => return response,
    };
    if actor.is_empty() || actor == "public" {
        return StatusCode::FORBIDDEN.into_response();
    }
    let missing = Arc::new(OnceLock::new());
    request.extensions_mut().insert(Grant {
        id,
        actor,
        scopes,
        missing: missing.clone(),
    });
    let mut response = next.run(request).await;
    if let Some(scope) = missing.get() {
        *response.status_mut() = StatusCode::FORBIDDEN;
        let challenge = format!(
            "Bearer error=\"insufficient_scope\", scope=\"{scope}\", resource_metadata=\"{}/.well-known/oauth-protected-resource/mcp/{id}\"",
            identity::origin(),
        );
        response
            .headers_mut()
            .insert(header::WWW_AUTHENTICATE, challenge.parse().unwrap());
    }
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    response
}

#[derive(Clone)]
struct Grant {
    id: Uuid,
    actor: String,
    scopes: Vec<String>,
    missing: Arc<OnceLock<&'static str>>,
}

tokio::task_local! {
    static CURRENT_GRANT: (Grant, PgPool, HeaderMap);
}

pub(super) async fn check_grant() -> std::result::Result<(), Status> {
    let Ok((grant, db, headers)) = CURRENT_GRANT.try_with(Clone::clone) else {
        return Ok(());
    };
    grant
        .recheck(&db, &headers)
        .await
        .map_err(|_| super::denied())
}

impl Service {
    pub(crate) async fn external_build(
        &self,
        actor: &str,
        id: Uuid,
    ) -> std::result::Result<Uuid, Status> {
        as_actor(actor.to_owned(), super::Host::open(self, id, None))
            .await
            .map(|host| host.build)
    }
}

fn denied() -> ErrorData {
    ErrorData::new(ErrorCode(-32003), "Endpoint access denied", None)
}

fn invalid_result() -> ErrorData {
    ErrorData::internal_error("Invalid endpoint response", None)
}

fn error(status: Status) -> ErrorData {
    match status.code() {
        Code::PermissionDenied | Code::Unauthenticated => denied(),
        Code::Aborted if status.message().starts_with("Unknown outcome: ") => {
            ErrorData::internal_error(status.message().to_owned(), None)
        }
        Code::InvalidArgument => ErrorData::invalid_params("Invalid MCP parameters", None),
        Code::NotFound => ErrorData::new(ErrorCode::RESOURCE_NOT_FOUND, "Resource not found", None),
        Code::Unimplemented => {
            ErrorData::new(ErrorCode::METHOD_NOT_FOUND, "Unknown MCP method", None)
        }
        _ => ErrorData::internal_error("Endpoint request failed", None),
    }
}

impl Grant {
    async fn dispatch<F: Future>(&self, db: &PgPool, headers: &HeaderMap, work: F) -> F::Output {
        let mut auth = HeaderMap::new();
        auth.insert(
            header::AUTHORIZATION,
            headers[header::AUTHORIZATION].clone(),
        );
        CURRENT_GRANT
            .scope(
                (self.clone(), db.clone(), auth),
                as_actor(self.actor.clone(), work),
            )
            .await
    }

    fn require(&self, method: &str) -> Result<()> {
        let required = if method == "tools/call" {
            "endpoint:call"
        } else {
            "endpoint:read"
        };
        if self.scopes.iter().any(|scope| {
            scope == required
                || (matches!(method, "initialize" | "server/discover") && scope == "endpoint:call")
        }) {
            return Ok(());
        }
        // The HTTP layer needs the scope determined from the decoded MCP method.
        let _ = self.missing.set(required);
        Err(denied())
    }

    async fn recheck(&self, db: &PgPool, headers: &HeaderMap) -> Result<()> {
        let (actor, scopes) = endpoint_bearer(db, headers, self.id)
            .await
            .map_err(|_| denied())?;
        (actor == self.actor && scopes == self.scopes)
            .then_some(())
            .ok_or_else(denied)
    }
}

struct Endpoint(Service);

impl Endpoint {
    async fn authorize<'a>(
        &self,
        context: &'a Context,
        method: &str,
    ) -> Result<(&'a Grant, &'a HeaderMap)> {
        let parts = context.extensions.get::<Parts>().ok_or_else(denied)?;
        let grant = parts.extensions.get::<Grant>().ok_or_else(denied)?;
        grant.require(method)?;
        // The request body may have taken time to arrive after the HTTP challenge check.
        grant.recheck(&self.0.0.db, &parts.headers).await?;
        Ok((grant, &parts.headers))
    }

    async fn call<T: DeserializeOwned>(
        &self,
        context: Context,
        method: &str,
        params: Value,
    ) -> Result<T> {
        let (grant, headers) = self.authorize(&context, method).await?;
        let invocation = Uuid::new_v4();
        let result = tokio::select! {
            _ = context.ct.cancelled() => return Err(if method=="tools/call" {
                ErrorData::internal_error(format!("Unknown outcome: {invocation}. Check current state before retrying."),None)
            } else {denied()}),
            value = super::INVOCATION.scope(invocation,grant.dispatch(&self.0.0.db, headers, super::external_call(&self.0, grant.id, method, params))) => value.map_err(error)?,
        };
        serde_json::from_value(result).map_err(|_| invalid_result())
    }

    async fn events(&self, context: Context, params: Value) -> Result<CustomResult> {
        let (grant, headers) = self.authorize(&context, "events/stream").await?;
        let stream = grant.dispatch(&self.0.0.db, headers, async {
            let mut events = super::external_events(&self.0, grant.id, params)
                .await
                .map_err(error)?;
            let mut check = tokio::time::interval(Duration::from_secs(15));
            check.tick().await;
            loop {
                let item = tokio::select! {
                    _ = check.tick() => {
                        grant.recheck(&self.0.0.db, headers).await?;
                        continue;
                    }
                    item = events.next() => item,
                };
                let Some(item) = item else { break };
                grant.recheck(&self.0.0.db, headers).await?;
                let (method, body) = item.map_err(error)?;
                let notification = event(method, &body, &context.id)?;
                context
                    .peer
                    .send_notification(ServerNotification::CustomNotification(notification))
                    .await
                    .map_err(|_| ErrorData::internal_error("Event stream closed", None))?;
            }
            Ok(CustomResult::new(json!({})))
        });
        tokio::select! {
            _ = context.ct.cancelled() => Ok(CustomResult::new(json!({}))),
            result = stream => result,
        }
    }
}

fn event(method: String, body: &str, id: &RequestId) -> Result<CustomNotification> {
    if !method.starts_with("notifications/events/") {
        return Err(invalid_result());
    }
    let mut params: Value = serde_json::from_str(body).map_err(|_| invalid_result())?;
    let meta = params
        .as_object_mut()
        .ok_or_else(invalid_result)?
        .entry("_meta")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(invalid_result)?;
    meta.insert("io.modelcontextprotocol/subscriptionId".into(), json!(id));
    Ok(CustomNotification::new(method, Some(params)))
}

fn negotiate(server: &mut ServerCapabilities, client: &ClientCapabilities) {
    const EVENTS: &str = "io.modelcontextprotocol/events";
    let supports = |key: &str| {
        client
            .extensions
            .as_ref()
            .is_some_and(|ext| ext.contains_key(key))
    };
    if let Some(extensions) = &mut server.extensions {
        extensions.retain(|key, _| supports(key));
    }
    if server.extra.contains_key("events") {
        if supports(EVENTS) {
            server
                .extensions
                .get_or_insert_default()
                .entry(EVENTS.into())
                .or_default();
        } else if !client.extra.contains_key("events") {
            server.extra.remove("events");
        }
    }
}

impl ServerHandler for Endpoint {
    fn get_info(&self) -> ServerConfig {
        // rmcp checks this synchronously before dispatching skills. Public capabilities
        // come from the authorized catalog in initialize and discover.
        ServerConfig::new(
            ServerCapabilities::builder()
                .enable_resources()
                .enable_skills()
                .build(),
        )
    }

    async fn initialize(
        &self,
        params: InitializeRequestParams,
        context: Context,
    ) -> Result<InitializeResult> {
        let mut result: InitializeResult = self.call(context, "initialize", json!(params)).await?;
        negotiate(&mut result.capabilities, &params.capabilities);
        Ok(result)
    }

    async fn discover(&self, context: Context) -> Result<DiscoverResult> {
        let client = context.client_capabilities().unwrap_or_default();
        let mut result: DiscoverResult = self.call(context, "server/discover", json!({})).await?;
        negotiate(&mut result.capabilities, &client);
        Ok(result)
    }

    async fn ping(&self, context: Context) -> Result<()> {
        self.call::<Value>(context, "ping", json!({}))
            .await
            .map(|_| ())
    }

    async fn list_tools(
        &self,
        params: Option<PaginatedRequestParams>,
        context: Context,
    ) -> Result<ListToolsResult> {
        self.call(context, "tools/list", json!(params)).await
    }

    async fn call_tool(
        &self,
        params: CallToolRequestParams,
        context: Context,
    ) -> Result<CallToolResponse> {
        self.call::<CallToolResult>(context, "tools/call", json!(params))
            .await
            .map(Into::into)
    }

    async fn list_resources(
        &self,
        params: Option<PaginatedRequestParams>,
        context: Context,
    ) -> Result<ListResourcesResult> {
        self.call(context, "resources/list", json!(params)).await
    }

    async fn list_resource_templates(
        &self,
        params: Option<PaginatedRequestParams>,
        context: Context,
    ) -> Result<ListResourceTemplatesResult> {
        self.call(context, "resources/templates/list", json!(params))
            .await
    }

    async fn read_resource(
        &self,
        params: ReadResourceRequestParams,
        context: Context,
    ) -> Result<ReadResourceResponse> {
        self.call::<ReadResourceResult>(context, "resources/read", json!(params))
            .await
            .map(Into::into)
    }

    async fn list_prompts(
        &self,
        params: Option<PaginatedRequestParams>,
        context: Context,
    ) -> Result<ListPromptsResult> {
        self.call(context, "prompts/list", json!(params)).await
    }

    async fn get_prompt(
        &self,
        params: GetPromptRequestParams,
        context: Context,
    ) -> Result<GetPromptResponse> {
        self.call::<GetPromptResult>(context, "prompts/get", json!(params))
            .await
            .map(Into::into)
    }

    async fn complete(
        &self,
        params: CompleteRequestParams,
        context: Context,
    ) -> Result<CompleteResult> {
        self.call(context, "completion/complete", json!(params))
            .await
    }

    async fn list_skills(
        &self,
        params: Option<PaginatedRequestParams>,
        context: Context,
    ) -> Result<ListSkillsResult> {
        self.call(context, "skills/list", json!(params)).await
    }

    async fn get_skill(
        &self,
        params: GetSkillRequestParams,
        context: Context,
    ) -> Result<GetSkillResult> {
        self.call(context, "skills/get", json!(params)).await
    }

    async fn on_custom_request(
        &self,
        request: CustomRequest,
        context: Context,
    ) -> Result<CustomResult> {
        let params = request.params.unwrap_or_else(|| json!({}));
        match request.method.as_str() {
            "events/stream" => self.events(context, params).await,
            "events/list" => self
                .call::<Value>(context, "events/list", params)
                .await
                .map(CustomResult::new),
            _ => Err(error(Status::unimplemented("Unknown MCP method"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{Body, to_bytes};
    use sha2::{Digest, Sha256};
    use tonic::codegen::Service as _;

    #[test]
    fn only_unknown_write_outcomes_expose_aborted_status() {
        let message = "Unknown outcome: e5265568-02bd-4249-b03c-dbe0249bad6c";
        assert_eq!(error(Status::aborted(message)).message, message);
        assert_eq!(
            error(Status::aborted("private")).message,
            "Endpoint request failed"
        );
        assert_eq!(
            error(Status::internal(message)).message,
            "Endpoint request failed"
        );
    }

    #[test]
    fn canonical_path_and_single_origin() {
        let id = Uuid::parse_str("12345678-abcd-4000-8000-123456789000").unwrap();
        let path = format!("/mcp/{id}");
        assert_eq!(endpoint(&path.parse().unwrap()), Some(id));
        for invalid in [
            "/mcp".into(),
            format!("/mcp/{}", id.simple()),
            format!("/mcp/{}", id.to_string().to_uppercase()),
            path.replace('a', "%61"),
            format!("{path}/"),
            format!("{path}?id={id}"),
        ] {
            assert_eq!(endpoint(&invalid.parse().unwrap()), None);
        }
        let mut headers = HeaderMap::new();
        assert!(valid_origin(&headers));
        headers.insert(header::ORIGIN, "null".parse().unwrap());
        assert!(!valid_origin(&headers));
        headers.insert(header::ORIGIN, identity::origin().parse().unwrap());
        assert!(valid_origin(&headers));
        headers.append(header::ORIGIN, identity::origin().parse().unwrap());
        assert!(!valid_origin(&headers));
    }

    #[test]
    fn read_and_call_are_independent() {
        let allows = |scope: &str, method: &str| {
            Grant {
                id: Uuid::nil(),
                actor: "alice".into(),
                scopes: vec![scope.into()],
                missing: Default::default(),
            }
            .require(method)
            .is_ok()
        };
        for method in ["server/discover", "initialize"] {
            assert!(allows("endpoint:read", method));
            assert!(allows("endpoint:call", method));
            assert!(!allows("artifacts:read", method));
        }
        assert!(allows("endpoint:call", "tools/call"));
        assert!(!allows("endpoint:read", "tools/call"));
        for method in [
            "tools/list",
            "resources/read",
            "skills/get",
            "prompts/get",
            "events/list",
            "events/stream",
        ] {
            assert!(allows("endpoint:read", method));
            assert!(!allows("endpoint:call", method));
        }
    }

    #[test]
    fn event_subscription_belongs_to_the_request() {
        let id = RequestId::Number(123);
        let method = "notifications/events/event";
        let body = r#"{"_meta":{"io.modelcontextprotocol/subscriptionId":0},"cursor":"next"}"#;
        let params = event(method.into(), body, &id).unwrap().params.unwrap();
        assert_eq!(
            params["_meta"]["io.modelcontextprotocol/subscriptionId"],
            123
        );
        assert_eq!(params["cursor"], "next");
        assert!(event("notifications/resources/updated".into(), body, &id).is_err());
        assert!(event(method.into(), "[]", &id).is_err());
        assert!(event(method.into(), r#"{"_meta":true}"#, &id).is_err());
    }

    #[tokio::test]
    #[ignore = "requires empty disposable ENDPOINT_HTTP_FIXTURE_DATABASE_URL with pgmq, OIDC_ISSUER and fixture OAUTH_KEY_PATH"]
    async fn stateless_discovery_stream_and_revocation() -> anyhow::Result<()> {
        let db = PgPool::connect(&std::env::var("ENDPOINT_HTTP_FIXTURE_DATABASE_URL")?).await?;
        let issuer = std::env::var("OIDC_ISSUER")?;
        std::env::var("OAUTH_KEY_PATH")?;
        sqlx::migrate::Migrator::new(std::path::Path::new("migrations"))
            .await?
            .run(&db)
            .await?;
        let (id, build) = (Uuid::new_v4(), Uuid::new_v4());
        let storage = crate::Storage {
            db: db.clone(),
            changes: tokio::sync::broadcast::channel(8).0,
            blobs: std::sync::Arc::new(object_store::memory::InMemory::new()),
        };
        let manifest = json!({"abi":1,"external":true,"events":[{"name":"ready"}]}).to_string();
        let hash = format!("{:x}", Sha256::digest(manifest.as_bytes()));
        storage
            .blobs
            .put(&format!("{}/{hash}", crate::OWNER).into(), manifest.into())
            .await?;
        let version = json!({"files":[{"path":"artifact.json","data":{"sha256":hash}}]});
        sqlx::query(
            "INSERT INTO users(id,issuer,subject,name) VALUES ('alice',$1,'alice','Alice')",
        )
        .bind(issuer)
        .execute(&db)
        .await?;
        sqlx::query("INSERT INTO documents(owner_id,kind,id,body,principal) VALUES ('default','artifact',$1,$2,'alice')")
            .bind(id).bind(json!({"versions":[version]})).execute(&db).await?;
        sqlx::query("INSERT INTO builds(id,artifact_id,version,shell_id,digest,status,actor,endpoint_abi) VALUES ($1,$2,1,'solid','demo','succeeded','alice',1)")
            .bind(build).bind(id).execute(&db).await?;
        sqlx::query("INSERT INTO promotions(artifact_id,active) VALUES ($1,$2)")
            .bind(id)
            .bind(build)
            .execute(&db)
            .await?;
        sqlx::query("INSERT INTO artifact_consents(actor,artifact_id,manifest,decision) VALUES ('alice',$1,$2,'approved')")
            .bind(id).bind(crate::access::manifest(&version)).execute(&db).await?;
        let token = "T".repeat(43);
        sqlx::query("INSERT INTO mcp_grants(id,user_id,client_id,redirect_uri,resource,scopes,challenge,allow_refresh,access_hash,access_expires_at,expires_at)
            VALUES ($1,'alice','fixture','http://localhost/cb',$2,'{endpoint:read}','',false,$3,now()+interval '1 hour',now()+interval '1 hour')")
            .bind(id).bind(format!("{}/mcp/{id}", identity::origin())).bind(Sha256::digest(token.as_bytes()).to_vec()).execute(&db).await?;
        let mut app = routes(Service(storage, crate::oauth::Service::new(db.clone())?));
        let rpc = |target: Uuid, method: &str, params: Value| {
            Request::post(format!("/mcp/{target}"))
                .header(header::HOST, "localhost")
                .header(header::ACCEPT, "application/json, text/event-stream")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .body(Body::from(
                    json!({"jsonrpc":"2.0","id":123,"method":method,"params":params}).to_string(),
                ))
                .unwrap()
        };
        let wrong = app
            .call(rpc(Uuid::new_v4(), "initialize", json!({})))
            .await?;
        assert_eq!(wrong.status(), StatusCode::UNAUTHORIZED);
        let mut foreign = rpc(id, "initialize", json!({}));
        foreign
            .headers_mut()
            .insert(header::ORIGIN, "https://foreign.test".parse()?);
        assert_eq!(app.call(foreign).await?.status(), StatusCode::FORBIDDEN);
        let init = json!({"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"test","version":"1"}});
        let response = app.call(rpc(id, "initialize", init)).await?;
        assert_eq!(response.status(), StatusCode::OK);
        assert!(!response.headers().contains_key("mcp-session-id"));
        let body: Value = serde_json::from_slice(&to_bytes(response.into_body(), 8192).await?)?;
        assert_eq!(body["result"]["protocolVersion"], "2025-11-25", "{body}");
        assert!(body["result"]["capabilities"].get("events").is_none());
        let caps = json!({"extensions":{"io.modelcontextprotocol/events":{}}});
        let params = json!({"_meta":{
            "io.modelcontextprotocol/protocolVersion":"2026-07-28",
            "io.modelcontextprotocol/clientInfo":{"name":"test","version":"1"},
            "io.modelcontextprotocol/clientCapabilities":caps,
        }});
        let mut discover = rpc(id, "server/discover", params);
        discover
            .headers_mut()
            .insert("mcp-method", "server/discover".parse()?);
        discover
            .headers_mut()
            .insert("mcp-protocol-version", "2026-07-28".parse()?);
        let response = app.call(discover).await?;
        let body: Value = serde_json::from_slice(&to_bytes(response.into_body(), 8192).await?)?;
        assert_eq!(
            body["result"]["capabilities"]["extensions"], caps["extensions"],
            "{body}"
        );
        let denied = app
            .call(rpc(id, "tools/call", json!({"name":"secret"})))
            .await?;
        assert_eq!(denied.status(), StatusCode::FORBIDDEN);
        assert!(
            denied.headers()[header::WWW_AUTHENTICATE]
                .to_str()?
                .contains("scope=\"endpoint:call\"")
        );
        let body: Value = serde_json::from_slice(&to_bytes(denied.into_body(), 8192).await?)?;
        assert_eq!(body["error"]["code"], -32003, "{body}");

        let response = app
            .call(rpc(id, "events/stream", json!({"name":"ready"})))
            .await?;
        assert_eq!(
            response.headers()[header::CONTENT_TYPE],
            "text/event-stream"
        );
        let mut stream = response.into_body().into_data_stream();
        let first = stream.next().await.unwrap()?;
        let text = std::str::from_utf8(&first)?;
        assert!(text.contains("notifications/events/active"), "{text}");
        assert!(
            text.contains("\"io.modelcontextprotocol/subscriptionId\":123"),
            "{text}"
        );
        let grant = Grant {
            id,
            actor: "alice".into(),
            scopes: vec!["endpoint:read".into()],
            missing: Default::default(),
        };
        let mut auth = HeaderMap::new();
        auth.insert(header::AUTHORIZATION, format!("Bearer {token}").parse()?);
        grant
            .dispatch(&db, &auth, async {
                check_grant().await?;
                sqlx::query("DELETE FROM mcp_grants WHERE id=$1")
                    .bind(id)
                    .execute(&db)
                    .await?;
                assert_eq!(
                    check_grant().await.unwrap_err().code(),
                    Code::PermissionDenied
                );
                anyhow::Ok(())
            })
            .await?;
        check_grant().await?;
        super::super::events::emit(&db, build, "alice", "ready", json!({"private":true})).await?;
        let last = tokio::time::timeout(Duration::from_secs(6), stream.next())
            .await?
            .unwrap()?;
        let text = std::str::from_utf8(&last)?;
        assert!(
            text.contains("-32003") && !text.contains("private"),
            "{text}"
        );
        let revoked = app.call(rpc(id, "events/list", json!({}))).await?;
        assert_eq!(revoked.status(), StatusCode::UNAUTHORIZED);
        assert!(
            revoked.headers()[header::WWW_AUTHENTICATE]
                .to_str()?
                .contains(&format!("/mcp/{id}\""))
        );
        Ok(())
    }
}
