use crate::{Storage, access, catalog, rules};
use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use rmcp::model::{CallToolResult, ContentBlock};
use schemars::{JsonSchema, schema_for};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use tonic::Status;
use uuid::Uuid;

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Empty {}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Artifact,
    Store,
    Connection,
}

impl Kind {
    fn path(self, id: String) -> Result<Path<(String, Uuid)>, Status> {
        let kind = match self {
            Self::Artifact => "artifact",
            Self::Connection => "connection",
            Self::Store => "store",
        };
        Ok(Path((kind.to_owned(), uuid(&id)?)))
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Target {
    kind: Kind,
    id: String,
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Update {
    kind: Kind,
    id: String,
    expected_revision: u32,
    /// Complete policy from get_access, with edits. Omitted grants are removed.
    acl: serde_json::Map<String, Value>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Impact {
    id: String,
    version: i32,
}

fn uuid(raw: &str) -> Result<Uuid, Status> {
    raw.parse()
        .map_err(|_| Status::invalid_argument("Expected a UUID"))
}

fn input<T: DeserializeOwned>(args: Value) -> Result<T, Status> {
    serde_json::from_value(args).map_err(|e| Status::invalid_argument(e.to_string()))
}

// Management tools are exclusive to the authenticated MCP transport. An
// artifact's built-in bridge never sees these, even with an unrestricted pin.
pub(super) fn tools() -> &'static [Value] {
    static TOOLS: std::sync::OnceLock<Vec<Value>> = std::sync::OnceLock::new();
    TOOLS.get_or_init(|| {
        let mut tools = catalog::tools().to_vec();
        tools.extend([
            json!({"name":"get_access","description":"Read the principal, ACL and access revision for an artifact, store or connection you administer.","inputSchema":schema_for!(Target)}),
            json!({"name":"update_access","description":"Replace the complete ACL at the get_access revision. Preserve unrelated members, authenticated and public grants, assignments and roles. A store policy change also advances its store revision.","inputSchema":schema_for!(Update)}),
            json!({"name":"list_launchable_artifacts","description":"List promoted applications you can launch, including shared apps.","inputSchema":schema_for!(Empty)}),
            json!({"name":"list_importable_artifacts","description":"List additional libraries you can import but cannot edit, without exposing source.","inputSchema":schema_for!(Empty)}),
            json!({"name":"notification_status","description":"List notification warnings for your installations.","inputSchema":schema_for!(Empty)}),
            json!({"name":"notification_impact","description":"Check notification warnings before promoting an artifact version.","inputSchema":schema_for!(Impact)}),
        ]);
        tools
    })
}

async fn invoke(storage: &Storage, name: &str, args: Value) -> Result<Value, Status> {
    let state = State(storage.db.clone());
    let result = match name {
        "get_access" => {
            let target: Target = input(args)?;
            access::read(state, target.kind.path(target.id)?).await
        }
        "update_access" => {
            let change: Update = input(args)?;
            access::save(
                state,
                change.kind.path(change.id)?,
                Json(json!({"acl":change.acl,"revision":change.expected_revision})),
            )
            .await
        }
        "notification_impact" => {
            let impact: Impact = input(args)?;
            rules::impact(state, Path((uuid(&impact.id)?, impact.version))).await
        }
        _ => {
            input::<Empty>(args)?;
            match name {
                "list_launchable_artifacts" => access::shared(state).await,
                "list_importable_artifacts" => access::imports(state).await,
                "notification_status" => rules::status(state).await,
                _ => return Err(Status::invalid_argument("Unknown tool")),
            }
        }
    };
    result.map(|Json(value)| value).map_err(|code| match code {
        StatusCode::BAD_REQUEST => Status::invalid_argument("Invalid policy or version"),
        StatusCode::CONFLICT => Status::aborted("Access changed; read the current policy again"),
        StatusCode::FORBIDDEN | StatusCode::NOT_FOUND => Status::permission_denied("Access denied"),
        _ => Status::internal("Management request failed"),
    })
}

pub(super) async fn call(storage: &Storage, method: &str, params: Value) -> Result<Value, Status> {
    if method == "tools/list" {
        return catalog::listing(json!({"tools":tools()}));
    }
    if method == "tools/call"
        && let Some(name) = params["name"].as_str()
        && !catalog::tools().iter().any(|t| t["name"] == name)
    {
        let args = params
            .get("arguments")
            .cloned()
            .unwrap_or_else(|| json!({}));
        let result = match invoke(storage, name, args).await {
            Ok(value) => CallToolResult::structured(value),
            Err(status) => {
                CallToolResult::error(vec![ContentBlock::text(status.message().to_owned())])
            }
        };
        return Ok(json!(result));
    }
    catalog::call(storage, method, params).await
}
