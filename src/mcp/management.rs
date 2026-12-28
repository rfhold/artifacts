use crate::{Storage, access, catalog, rules, sessions};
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

/// `OpenCode` names the calling session here. It says who called, not what they may do.
pub(super) const SESSION: &str = "ai.opencode/sessionID";

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Link {
    artifact_id: String,
    /// Defaults to the calling session when the client names it.
    session_id: Option<String>,
    /// What this session is working on, shown to the person on the page.
    label: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Unlink {
    artifact_id: String,
    /// Only unlink if this session still holds the link.
    session_id: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Show {
    artifact_id: String,
    /// The artifact's own route, such as /models/lid/section.
    route: String,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Answer {
    /// The message ID from the event or from link_session.
    id: String,
    /// One or two plain sentences the person reads on the page.
    reply: String,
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
            json!({"name":"link_session","description":"Link this session to an artifact you can edit, so what the person sends from its page reaches this session. Replaces any other session. Returns unanswered messages and the event to subscribe to for new ones.","inputSchema":schema_for!(Link)}),
            json!({"name":"unlink_session","description":"Stop receiving an artifact's messages. Unanswered ones wait for the next session.","inputSchema":schema_for!(Unlink)}),
            json!({"name":"list_session_links","description":"List your linked artifacts and the artifact pages you have open, with their current routes.","inputSchema":schema_for!(Empty)}),
            json!({"name":"show_page","description":"Move the person's open pages of an artifact to a route. When openPages is 0, open the returned url for them instead. A page with unsaved edits stays where it is; list_session_links shows the route each page is on.","inputSchema":schema_for!(Show)}),
            json!({"name":"answer_message","description":"Answer a message sent from an artifact once it is handled. The reply appears on the page.","inputSchema":schema_for!(Answer)}),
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

async fn linked(
    storage: &Storage,
    name: &str,
    caller: Option<&str>,
    args: Value,
) -> Result<Value, Status> {
    let db = &storage.db;
    match name {
        "link_session" => {
            let link: Link = input(args)?;
            let session = link.session_id.as_deref().or(caller).unwrap_or_default();
            sessions::link(db, uuid(&link.artifact_id)?, session, link.label.as_deref()).await
        }
        "unlink_session" => {
            let link: Unlink = input(args)?;
            sessions::unlink(db, uuid(&link.artifact_id)?, link.session_id.as_deref()).await
        }
        "list_session_links" => {
            input::<Empty>(args)?;
            sessions::list(db).await
        }
        "show_page" => {
            let show: Show = input(args)?;
            sessions::show(db, uuid(&show.artifact_id)?, &show.route).await
        }
        "answer_message" => {
            let answer: Answer = input(args)?;
            sessions::answer(db, uuid(&answer.id)?, &answer.reply).await
        }
        _ => invoke(storage, name, args).await,
    }
}

pub(super) async fn call(storage: &Storage, method: &str, params: Value) -> Result<Value, Status> {
    if method == "tools/list" {
        return catalog::listing(json!({"tools":tools()}));
    }
    if method == "events/list" {
        let mut events = crate::events::list();
        events.push(sessions::event());
        return catalog::listing(json!({"events":events}));
    }
    if method == "tools/call"
        && let Some(name) = params["name"].as_str()
        && !catalog::tools().iter().any(|t| t["name"] == name)
    {
        let args = params
            .get("arguments")
            .cloned()
            .unwrap_or_else(|| json!({}));
        let caller = params["_meta"][SESSION].as_str();
        let result = match linked(storage, name, caller, args).await {
            Ok(value) => CallToolResult::structured(value),
            Err(status) => {
                CallToolResult::error(vec![ContentBlock::text(status.message().to_owned())])
            }
        };
        return Ok(json!(result));
    }
    catalog::call(storage, method, params).await
}
