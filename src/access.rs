use crate::{OWNER, identity, internal, launch, rpc::*};
use axum::{
    Json, Router,
    body::Body,
    extract::{Path, Request, State},
    http::StatusCode,
    middleware::Next,
    response::{IntoResponse, Response},
    routing::get,
};
use http_body_util::{BodyExt, StreamBody};
use serde_json::{Value, json};
use sqlx::PgPool;
use tonic::Status;
use uuid::Uuid;

tokio::task_local! {
    static SESSION: Vec<u8>;
    static ACTOR: String;
    static STORE_IO: ();
}

pub fn session() -> Option<Vec<u8>> {
    SESSION.try_with(Clone::clone).ok()
}

pub async fn as_actor<F: Future>(actor: String, work: F) -> F::Output {
    ACTOR.scope(actor, work).await
}
pub fn actor() -> String {
    ACTOR.try_with(Clone::clone).unwrap_or_default()
}
pub async fn store_io<F: Future>(work: F) -> F::Output {
    STORE_IO.scope((), work).await
}
pub fn internal_store() -> bool {
    STORE_IO.try_with(|_| ()).is_ok()
}

pub async fn blob_allowed(
    db: &mut sqlx::PgConnection,
    actor: &str,
    hash: &str,
) -> Result<bool, Status> {
    sqlx::query_scalar("SELECT EXISTS(SELECT FROM blob_uploads WHERE principal=$1 AND hash=$2)
       OR EXISTS(SELECT FROM documents d, LATERAL jsonb_array_elements(d.body->'versions') v
         WHERE kind='artifact' AND can_access(principal,acl,$1,'edit')
         AND v->'files' @> jsonb_build_array(jsonb_build_object('data',jsonb_build_object('sha256',$2::text))))")
      .bind(actor).bind(hash).fetch_one(db).await.map_err(internal)
}

pub async fn allowed(db: &PgPool, kind: &str, id: Uuid, right: &str) -> Result<(), Status> {
    if sqlx::query_scalar::<_,bool>("SELECT can_access(principal,acl,$4,$5) FROM documents WHERE owner_id=$1 AND kind=$2 AND id=$3")
        .bind(OWNER).bind(kind).bind(id).bind(actor()).bind(right).fetch_optional(db).await.map_err(internal)?.unwrap_or(false){
        Ok(())
    } else {Err(Status::permission_denied("Access denied"))}
}

pub async fn guard(State(db): State<PgPool>, req: Request, next: Next) -> Response {
    let headers = req.headers();
    if headers
        .get("origin")
        .is_some_and(|v| v.as_bytes() != identity::origin().as_bytes())
        || (req.method() != axum::http::Method::GET
            && !headers.contains_key("origin")
            && !headers.contains_key("x-artifacts-client"))
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Ok(Some(id)) = identity::user(&db, headers).await else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let Some(hash) = identity::session_hash(headers) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let streaming = matches!(
        req.uri().path(),
        "/artifacts.v1.BuildService/WatchBuild"
            | "/artifacts.v1.BridgeService/Watch"
            | "/artifacts.v1.BridgeService/Listen"
            | "/artifacts.v1.BridgeService/StreamEvents"
    );
    let response = SESSION
        .scope(hash.clone(), as_actor(id.clone(), next.run(req)))
        .await;
    if streaming {
        response.map(|body| live_body(db, id, hash, body))
    } else {
        response
    }
}

fn live_body(db: PgPool, id: String, hash: Vec<u8>, mut body: Body) -> Body {
    Body::new(StreamBody::new(async_stream::stream! {
        let mut check = tokio::time::interval(std::time::Duration::from_secs(15));
        check.tick().await;
        loop {
            let next = tokio::select! {
                _ = check.tick() => None,
                item = body.frame() => match item {
                    None => break,
                    Some(frame) => Some(frame),
                },
            };
            let active = sqlx::query_scalar::<_,bool>(
                "SELECT EXISTS(SELECT FROM browser_sessions WHERE user_id=$1
                 AND token_hash=$2 AND expires_at>now())",
            ).bind(&id).bind(&hash).fetch_one(&db).await.unwrap_or(false);
            if !active {
                yield Err(axum::Error::new(Status::unauthenticated("Session expired")));
                break;
            }
            if let Some(frame) = next {
                yield frame;
            }
        }
    }))
}

pub async fn agent(State(db): State<PgPool>, req: Request, next: Next) -> Response {
    match crate::authorization::bearer(&db, req.headers()).await {
        Ok(_) => next.run(req).await,
        Err(response) => response,
    }
}

pub fn manifest(version: &Value) -> Value {
    let mut result = json!({"bindings":{},"publicAccess":version["access"]["publicAccess"]});
    if crate::endpoints::declared(version) {
        for file in version["files"].as_array().into_iter().flatten() {
            if let Some(path) = file["path"]
                .as_str()
                .filter(|p| crate::endpoints::private(p))
            {
                result["server"][path] = file["data"]["sha256"].clone();
            }
        }
    }
    if let Ok(bindings) = launch::bindings(version) {
        for mut b in bindings {
            b.operations.sort_unstable();
            b.operations.dedup();
            b.tools.sort();
            b.tools.dedup();
            b.resource_prefixes.sort();
            b.resource_prefixes.dedup();
            let alias = b.alias.clone();
            let operations = b
                .operations
                .iter()
                .filter_map(|op| BridgeOperation::try_from(*op).ok())
                .map(|op| op.as_str_name())
                .collect::<Vec<_>>();
            result["bindings"][&alias] = json!({"grant":b,"operations":operations,"purpose":version["access"]["purposes"][&alias]});
        }
    }
    if let Some(imports) = version["imports"].as_object() {
        for (alias, pin) in imports {
            result["imports"][alias] = json!({"artifactId":pin["artifactId"],"requirements":pin["requirements"],"bindings":pin["bindings"]});
        }
    }
    result
}

pub fn public_bindings(version: &Value) -> Result<Vec<Binding>, Status> {
    let invalid =
        || Status::invalid_argument("Public access requires explicit store targets and operations");
    let mut result = vec![];
    let Some(list) = version["access"].get("publicAccess") else {
        return Ok(result);
    };
    let bindings = launch::bindings(version)?;
    let dependencies = crate::dependencies::grants(version).map_err(|_| invalid())?;
    for alias in list.as_array().ok_or_else(invalid)? {
        let b = bindings
            .iter()
            .find(|b| alias == &b.alias)
            .ok_or_else(invalid)?;
        if dependencies.iter().any(|g| g.binding.alias == b.alias) {
            result.push(b.clone());
            continue;
        }
        if b.connection_id != "artifacts"
            || b.resource_prefixes.is_empty()
            || b.resource_prefixes.iter().any(|s| {
                s.strip_prefix("artifacts://stores/")
                    .and_then(|x| x.split_once('/'))
                    .is_none_or(|(id, _)| Uuid::parse_str(id).is_err())
            })
            || b.tools.is_empty()
            || b.tools.iter().any(|t| {
                !matches!(
                    t.as_str(),
                    "find_records"
                        | "get_record"
                        | "write_batch"
                        | "list_related_records"
                        | "list_objects"
                        | "read_object"
                        | "put_object"
                        | "move_object"
                        | "delete_object"
                )
            })
        {
            return Err(invalid());
        }
        let mut b = b.clone();
        b.operations
            .retain(|op| *op == BridgeOperation::CallTool as i32);
        if b.operations.is_empty() {
            return Err(invalid());
        }
        result.push(b);
    }
    Ok(result)
}

pub fn validate(v: &Value) -> Result<(), Status> {
    for b in launch::bindings(v)? {
        if v["access"]["purposes"][&b.alias]
            .as_str()
            .is_none_or(|s| s.trim().is_empty() || s.len() > 1024)
        {
            return Err(Status::invalid_argument(format!(
                "Describe the purpose of {}",
                b.alias
            )));
        }
    }
    public_bindings(v)?;
    Ok(())
}

pub fn routes(db: PgPool) -> Router {
    Router::new()
        .route("/access", get(shared))
        .route("/access/imports", get(imports))
        .route("/access/{kind}/{id}", get(read).put(save))
        .with_state(db)
}
type Api = Result<Json<Value>, StatusCode>;
pub(crate) async fn imports(State(db): State<PgPool>) -> Api {
    let rows=sqlx::query_scalar::<_,Value>("SELECT jsonb_build_object('id',id,'promoted',body->'promoted',
        'versions',(SELECT jsonb_agg(jsonb_build_object('title',v->'title','requirements',v->'requirements','shellId',v->'shellId') ORDER BY n)
        FROM jsonb_array_elements(body->'versions') WITH ORDINALITY AS versions(v,n)))
        FROM documents WHERE owner_id=$1 AND kind='artifact' AND can_access(principal,acl,$2,'import')
        AND NOT can_access(principal,acl,$2,'edit')")
        .bind(OWNER).bind(actor()).fetch_all(&db).await.map_err(|_|StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(json!({"artifacts":rows})))
}
pub(crate) async fn shared(State(db): State<PgPool>) -> Api {
    let rows=sqlx::query_scalar::<_,Value>("SELECT jsonb_build_object('id',d.id,'title',d.body->'versions'->(b.version-1)->>'title','origin',o.origin)
      FROM documents d JOIN origins o ON o.id=d.origin_id JOIN promotions p ON p.artifact_id=d.id JOIN builds b ON b.id=p.active
      WHERE d.kind='artifact' AND can_access(d.principal,d.acl,$1,'view')")
      .bind(actor()).fetch_all(&db).await.map_err(|_|StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(json!({"artifacts":rows})))
}
pub(crate) async fn read(State(db): State<PgPool>, Path((kind, id)): Path<(String, Uuid)>) -> Api {
    sqlx::query_scalar::<_,Value>("SELECT jsonb_build_object('principal',principal,'acl',acl,'revision',acl_revision) FROM documents
        WHERE owner_id=$1 AND kind=$2 AND id=$3 AND can_access(principal,acl,$4,'admin')")
        .bind(OWNER).bind(kind).bind(id).bind(actor()).fetch_optional(&db).await.map_err(|_|StatusCode::INTERNAL_SERVER_ERROR)?.map(Json).ok_or(StatusCode::FORBIDDEN)
}
pub(crate) async fn save(
    State(db): State<PgPool>,
    Path((kind, id)): Path<(String, Uuid)>,
    Json(body): Json<Value>,
) -> Api {
    let acl = &body["acl"];
    if !acl.is_object() || (kind != "artifact" && acl["public"] == true) {
        return Err(StatusCode::BAD_REQUEST);
    }
    let revision = body["revision"].as_i64().ok_or(StatusCode::BAD_REQUEST)?;
    let result=sqlx::query_scalar::<_,Value>("UPDATE documents SET acl=$5,acl_revision=acl_revision+1,revision=revision+CASE WHEN kind='store' THEN 1 ELSE 0 END WHERE owner_id=$1 AND kind=$2 AND id=$3
        AND can_access(principal,acl,$4,'admin') AND acl_revision=$6 RETURNING jsonb_build_object('principal',principal,'acl',acl,'revision',acl_revision)")
        .bind(OWNER).bind(kind).bind(id).bind(actor()).bind(acl).bind(revision).fetch_optional(&db).await.map_err(|_|StatusCode::INTERNAL_SERVER_ERROR)?;
    result.map(Json).ok_or(StatusCode::CONFLICT)
}
