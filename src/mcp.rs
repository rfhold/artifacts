use crate::{Storage, bridge, catalog};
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
        method: &str,
        params: Value,
    ) -> Result<T, ErrorData> {
        let value = catalog::call(&self.storage, method, params)
            .await
            .map_err(error)?;
        serde_json::from_value(value).map_err(|e| ErrorData::internal_error(e.to_string(), None))
    }
}

impl ServerHandler for Artifacts {
    fn get_info(&self) -> ServerConfig {
        catalog::info()
    }

    fn get_tool(&self, name: &str) -> Option<Tool> {
        let descriptor = catalog::tools().iter().find(|t| t["name"] == name)?;
        serde_json::from_value(descriptor.clone()).ok()
    }

    async fn list_tools(
        &self,
        params: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        self.dispatch("tools/list", json!(params)).await
    }

    async fn call_tool(
        &self,
        params: CallToolRequestParams,
        _: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        self.dispatch::<CallToolResult>("tools/call", json!(params))
            .await
            .map(Into::into)
    }

    async fn list_resources(
        &self,
        params: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> Result<ListResourcesResult, ErrorData> {
        self.dispatch("resources/list", json!(params)).await
    }

    async fn list_resource_templates(
        &self,
        params: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> Result<ListResourceTemplatesResult, ErrorData> {
        self.dispatch("resources/templates/list", json!(params))
            .await
    }

    async fn read_resource(
        &self,
        params: ReadResourceRequestParams,
        _: RequestContext<RoleServer>,
    ) -> Result<ReadResourceResponse, ErrorData> {
        self.dispatch::<ReadResourceResult>("resources/read", json!(params))
            .await
            .map(Into::into)
    }

    async fn on_custom_request(
        &self,
        request: CustomRequest,
        context: RequestContext<RoleServer>,
    ) -> Result<CustomResult, ErrorData> {
        if request.method == "events/stream" {
            let mut stream =
                crate::events::stream(&self.storage, request.params.unwrap_or_default())
                    .await
                    .map_err(error)?;
            loop {
                let item = tokio::select! {
                    _ = context.ct.cancelled() => break,
                    item = stream.next() => item,
                };
                let Some(item) = item else { break };
                let (method, params) = item.map_err(error)?;
                let mut params: Value = serde_json::from_str(&params)
                    .map_err(|_| ErrorData::internal_error("Invalid event notification", None))?;
                params["_meta"] = json!({"io.modelcontextprotocol/subscriptionId":context.id});
                let notification = CustomNotification::new(method, Some(params));
                context
                    .peer
                    .send_notification(ServerNotification::CustomNotification(notification))
                    .await
                    .map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
            }
            return Ok(CustomResult::new(json!({})));
        }
        if request.method != "events/list" {
            return Err(ErrorData::new(
                ErrorCode::METHOD_NOT_FOUND,
                request.method,
                None,
            ));
        }
        self.dispatch("events/list", request.params.unwrap_or_default())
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
        let mut stream = bridge::listen(&self.storage, json!({"notifications":context.accepted()}))
            .await
            .map_err(error)?;
        loop {
            let event = tokio::select! {
                _=context.cancelled()=>return Ok(()),
                item=stream.next()=>item,
            };
            let Some(event) = event else { return Ok(()) };
            let (method, params) = event.map_err(error)?;
            let sink = context.sink();
            let result = match method.as_str() {
                "notifications/resources/list_changed" => sink.notify_resource_list_changed().await,
                "notifications/resources/updated" => {
                    let params: Value = serde_json::from_str(&params)
                        .map_err(|_| ErrorData::internal_error("Invalid notification", None))?;
                    let uri = params["uri"]
                        .as_str()
                        .ok_or_else(|| ErrorData::internal_error("Missing resource URI", None))?;
                    sink.notify_resource_updated(uri).await
                }
                _ => continue,
            };
            result.map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
        }
    }
}
