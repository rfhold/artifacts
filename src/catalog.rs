use crate::{
    Storage, builds,
    mcp::skills,
    rpc::{
        artifact_service_server::ArtifactService, build_service_server::BuildService,
        connection_service_server::ConnectionService, storage_service_server::StorageService, *,
    },
    shells, stores,
};
use rmcp::model::{
    CallToolResult, ContentBlock, DiscoverResult, ProtocolVersion, ServerCapabilities, ServerConfig,
};
use schemars::{JsonSchema, schema_for};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tonic::{Request, Status};

mod artifacts;
mod connections;
mod jobs;
mod resources;
use artifacts::*;
use connections::*;
use jobs::*;
pub(crate) use resources::object_uri;

type Output = Result<Value, Status>;

pub fn info() -> ServerConfig {
    let mut capabilities = ServerCapabilities::builder()
        .enable_tools()
        .enable_resources()
        .enable_resources_subscribe()
        .enable_resources_list_changed()
        .build();
    capabilities.extra.insert("events".into(), json!({}));
    if !skills::catalog().is_empty() {
        capabilities.extensions = ServerCapabilities::builder()
            .enable_skills()
            .build()
            .extensions;
    }
    capabilities
        .extensions
        .get_or_insert_default()
        .insert("io.modelcontextprotocol/events".into(), Default::default());
    ServerConfig::new(capabilities).with_server_info(rmcp::model::Implementation::new(
        "artifacts",
        env!("CARGO_PKG_VERSION"),
    ))
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Empty {}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Id {
    id: String,
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Revision {
    id: String,
    expected_revision: u32,
}

macro_rules! catalog {
    ($($name:ident($args:ty): $description:literal),* $(,)?) => {
        pub(super) fn tools() -> &'static [Value] {
            static TOOLS: std::sync::OnceLock<Vec<Value>> = std::sync::OnceLock::new();
            TOOLS.get_or_init(|| {
                let mut list = vec![$(json!({
                    "name": stringify!($name), "description": $description,
                    "inputSchema": schema_for!($args),
                })),*];
                list.extend(stores::tools());
                list
            })
        }

        async fn invoke(storage: &Storage, name: &str, args: Value) -> Output {
            match name {
                $(stringify!($name) => {
                    let input: $args = serde_json::from_value(args)
                        .map_err(|e| Status::invalid_argument(e.to_string()))?;
                    $name(storage, input).await
                }),*,
                _ => stores::call(storage, name, args).await,
            }
        }
    };
}

catalog! {
    list_shells(Empty): "List bundled shells, entry points and starter source.",
    list_artifacts(Empty): "List artifacts, revisions and their latest and promoted versions.",
    get_artifact(Id): "Get an artifact with its latest saved version and file manifest.",
    create_artifact(Create): "Create an artifact and save version 1 without publishing it.",
    update_artifact(Update): "Append an unpublished version. Omitted fields inherit from the latest version.",
    delete_artifact(Revision): "Delete an artifact and its builds at the expected revision.",
    list_artifact_versions(Id): "List saved versions of an artifact.",
    get_artifact_version(Version): "Get one immutable version and its file manifest. Read files via the files resource.",
    promote_artifact(Promote): "Build and publish a saved version if compilation succeeds.",
    request_build(BuildRequest): "Compile a saved version without promoting it.",
    list_builds(BuildList): "List an artifact's builds, newest first.",
    get_build(Id): "Get build status and error by build ID.",
    get_build_logs(Logs): "Get a page of build logs after a sequence number.",
    cancel_build(Id): "Cancel an unfinished build.",
    list_origins(Empty): "List runtime origins, IDs and assigned artifact IDs.",
    create_origin(NewOrigin): "Register a new runtime origin, e.g. http://test.localhost:8081.",
    update_origin(EditOrigin): "Replace a registered runtime origin.",
    delete_origin(Id): "Delete an unused runtime origin.",
    list_connections(Empty): "List the built-in Artifacts server and configured remote servers.",
    get_connection(Id): "Get public connection settings and revision.",
    create_connection(Remote): "Register a remote HTTP MCP server.",
    update_connection(EditConnection): "Replace remote server settings. Endpoint, auth or scope changes invalidate authorization.",
    delete_connection(Revision): "Delete a remote connection and its authorization.",
    test_connection(Id): "Perform a handshake with a registered server.",
}

async fn documents(
    storage: &Storage,
    kind: DocumentKind,
) -> Result<Vec<(String, u32, Value)>, Status> {
    storage
        .list_documents(Request::new(ListDocumentsRequest { kind: kind as i32 }))
        .await?
        .into_inner()
        .documents
        .into_iter()
        .map(|d| {
            let body = serde_json::from_str(&d.json).map_err(crate::internal)?;
            Ok((d.id, d.revision, body))
        })
        .collect()
}

async fn document(storage: &Storage, kind: DocumentKind, id: &str) -> Result<(u32, Value), Status> {
    let id = uuid::Uuid::parse_str(id).map_err(|_| Status::invalid_argument("Invalid ID"))?;
    crate::access::allowed(
        &storage.db,
        crate::kind_name(kind)?,
        id,
        if kind == DocumentKind::Artifact {
            "edit"
        } else {
            "owner"
        },
    )
    .await?;
    let (revision, body) = sqlx::query_as::<_, (i32, Value)>(
        "SELECT revision,body FROM documents WHERE owner_id=$1 AND kind=$2 AND id=$3",
    )
    .bind(crate::OWNER)
    .bind(crate::kind_name(kind)?)
    .bind(id)
    .fetch_optional(&storage.db)
    .await
    .map_err(crate::internal)?
    .ok_or_else(|| Status::not_found("Document not found"))?;
    Ok((revision as u32, body))
}

async fn write(
    storage: &Storage,
    kind: DocumentKind,
    id: &str,
    expected_revision: u32,
    body: Option<&Value>,
) -> Result<u32, Status> {
    Ok(storage
        .write_document(Request::new(WriteDocumentRequest {
            kind: kind as i32,
            id: id.to_owned(),
            expected_revision,
            json: body.map(Value::to_string),
        }))
        .await?
        .into_inner()
        .revision)
}

pub(crate) fn listing(mut page: Value) -> Output {
    page["resultType"] = "complete".into();
    page["ttlMs"] = 0.into();
    page["cacheScope"] = "private".into();
    Ok(page)
}

pub async fn call(storage: &Storage, method: &str, params: Value) -> Output {
    match method {
        "server/discover" => Ok(json!(DiscoverResult::from_server_info(
            ProtocolVersion::KNOWN_VERSIONS.to_vec(),
            info()
        ))),
        "ping" => Ok(json!({})),
        "events/list" => listing(json!({"events":crate::events::list()})),
        "skills/list" if !params["cursor"].is_null() => {
            Err(Status::invalid_argument("Unknown skill cursor"))
        }
        "skills/list" => listing(json!({"skills":skills::catalog()})),
        "skills/get" => {
            let skill = skills::catalog()
                .iter()
                .find(|s| params["uri"] == s.uri)
                .ok_or_else(|| Status::invalid_argument("Unknown skill"))?;
            Ok(json!({"skill":skill,"ttlMs":0,"cacheScope":"private"}))
        }
        "tools/list" => listing(json!({"tools":tools()})),
        "tools/call" => {
            let name = params["name"]
                .as_str()
                .ok_or_else(|| Status::invalid_argument("Tool name required"))?;
            if !tools().iter().any(|tool| tool["name"] == name) {
                return Err(Status::invalid_argument("Unknown tool"));
            }
            let args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            if !args.is_object() {
                return Err(Status::invalid_argument("Expected an arguments object"));
            }
            let result = match invoke(storage, name, args).await {
                Ok(value) => CallToolResult::structured(value),
                Err(status) => {
                    CallToolResult::error(vec![ContentBlock::text(status.message().to_owned())])
                }
            };
            Ok(json!(result))
        }
        "resources/list" => listing(resources::list()),
        "resources/templates/list" => listing(resources::templates()),
        "resources/read" => {
            if let Some(uri) = params["uri"]
                .as_str()
                .filter(|uri| uri.starts_with("skill://"))
            {
                return skills::read(uri)
                    .map(|r| json!(r))
                    .map_err(|_| Status::invalid_argument("Unknown skill file"));
            }
            resources::read(
                storage,
                params["uri"]
                    .as_str()
                    .ok_or_else(|| Status::invalid_argument("URI required"))?,
            )
            .await
        }
        _ => Err(Status::unimplemented("Unknown MCP method")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rmcp::model::{
        ListResourceTemplatesResult, ListResourcesResult, ListToolsResult, ReadResourceResult,
    };

    #[test]
    fn external_types_accept_catalog_and_legacy_inputs() {
        let _: ListResourcesResult = serde_json::from_value(resources::list()).unwrap();
        let _: ListResourceTemplatesResult =
            serde_json::from_value(resources::templates()).unwrap();
        let list: ListToolsResult = serde_json::from_value(json!({"tools":tools()})).unwrap();
        let names = list
            .tools
            .iter()
            .map(|tool| tool.name.as_ref())
            .collect::<std::collections::HashSet<_>>();
        assert_eq!(names.len(), list.tools.len());
        for name in [
            "create_artifact",
            "promote_artifact",
            "get_build",
            "create_origin",
            "list_origins",
            "write_batch",
            "read_object",
            "move_object",
        ] {
            assert!(names.contains(name), "Missing {name}");
        }
        let schema = |name: &str| {
            &tools().iter().find(|tool| tool["name"] == name).unwrap()["inputSchema"]["properties"]
        };
        assert!(schema("create_artifact")["shell_id"].is_object());
        assert!(schema("promote_artifact")["expected_revision"].is_object());
        assert!(schema("update_artifact")["expectedRevision"].is_object());
    }

    #[tokio::test]
    async fn tools_and_resources_agree_and_reject_builtin_edits() {
        let storage = Storage {
            changes: tokio::sync::broadcast::channel(8).0,
            db: sqlx::PgPool::connect_lazy("postgres://localhost/artifacts").unwrap(),
            blobs: std::sync::Arc::new(object_store::memory::InMemory::new()),
        };
        let tool = call(&storage, "tools/call", json!({"name":"list_shells"}))
            .await
            .unwrap();
        let resource = call(
            &storage,
            "resources/read",
            json!({"uri":"artifacts://shells"}),
        )
        .await
        .unwrap();
        let _: CallToolResult = serde_json::from_value(tool.clone()).unwrap();
        let _: ReadResourceResult = serde_json::from_value(resource.clone()).unwrap();
        assert_eq!(resource["contents"][0]["text"], tool["content"][0]["text"]);
        assert_eq!(tool["structuredContent"]["shells"][0]["id"], "solid-v0");
        let denied = call(
            &storage,
            "tools/call",
            json!({"name":"delete_connection","arguments":{"id":"artifacts","expectedRevision":1}}),
        )
        .await
        .unwrap();
        assert_eq!(denied["isError"], true);
        assert!(
            call(&storage, "tools/call", json!({"name":"bridge_pass"}))
                .await
                .is_err()
        );
    }
}
