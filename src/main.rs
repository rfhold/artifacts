use std::{env, path::Path};

use object_store::{ObjectStore, aws::AmazonS3Builder};
use serde_json::Value;
use sha2::{Digest, Sha256};
use sqlx::{PgPool, migrate::Migrator};
use tonic::{Request, Response, Status, service::Routes};
use tower_http::services::{ServeDir, ServeFile};

mod access;
mod appearance;
mod authorization;
mod bridge;
mod builds;
mod catalog;
mod dependencies;
mod endpoints;
mod events;
mod graph;
mod handoff;
mod icons;
mod identity;
mod intents;
mod launch;
mod mcp;
mod oauth;
mod push;
mod pwa;
mod queue;
mod remote;
mod remote_events;
mod rules;
mod runtime;
#[path = "endpoints/runner/sidecar.rs"]
mod runtime_sidecar;
mod sessions;
mod shells;
mod stores;
mod worker;
mod rpc {
    tonic::include_proto!("artifacts.v1");
}
use rpc::{
    storage_service_server::{StorageService, StorageServiceServer},
    *,
};

// Physical namespace retained for historical S3 keys and document foreign keys.
const OWNER: &str = "default";
const LIMIT: usize = 64 * 1024 * 1024;
const MCP_RESPONSE_LIMIT: usize = 96 * 1024 * 1024;

#[derive(Clone)]
struct Storage {
    changes: tokio::sync::broadcast::Sender<String>,
    db: PgPool,
    blobs: std::sync::Arc<dyn ObjectStore>,
}

fn internal(err: impl std::fmt::Display) -> Status {
    eprintln!("storage: {err}");
    Status::internal("Storage operation failed")
}

fn kind_name(kind: DocumentKind) -> Result<&'static str, Status> {
    match kind {
        DocumentKind::Artifact => Ok("artifact"),
        DocumentKind::Store => Ok("store"),
        DocumentKind::Connection => Ok("connection"),
        DocumentKind::Unspecified => Err(Status::invalid_argument("Missing document kind")),
    }
}

fn valid_hash(hash: &str) -> bool {
    hash.len() == 64
        && hash
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

fn validate_items(items: &Value, files: bool) -> Result<(), Status> {
    let mut paths = std::collections::HashSet::new();
    let invalid = || Status::invalid_argument("Invalid item path or data");
    for item in items.as_array().ok_or_else(invalid)? {
        let path = item["path"].as_str().ok_or_else(invalid)?;
        let data = &item["data"];
        if !paths.insert(path)
            || path.split('/').any(|s| matches!(s.trim(), "" | "." | ".."))
            || (files && !data["sha256"].as_str().is_some_and(valid_hash))
            || (!files && !data.is_string())
        {
            return Err(invalid());
        }
    }
    Ok(())
}

fn validate(kind: DocumentKind, old: Option<&Value>, body: &Value) -> Result<(), Status> {
    let invalid = || Status::invalid_argument("Invalid configuration document");
    if !body.is_object() {
        return Err(invalid());
    }
    match kind {
        DocumentKind::Artifact => {
            if body.get("promoted") != old.and_then(|v| v.get("promoted")) {
                return Err(Status::failed_precondition(
                    "Use Promote to activate a successful build",
                ));
            }
            if let Some(origin) = body.get("originId") {
                let id = origin.as_str().ok_or_else(invalid)?;
                if !id.is_empty()
                    && uuid::Uuid::parse_str(id)
                        .map_err(|_| invalid())?
                        .to_string()
                        != id
                {
                    return Err(invalid());
                }
            }
            let versions = body["versions"].as_array().ok_or_else(invalid)?;
            let previous = match old {
                Some(v) => v["versions"].as_array().ok_or_else(invalid)?.as_slice(),
                None => &[],
            };
            if versions.is_empty()
                || !versions.starts_with(previous)
                || versions.len() > previous.len() + 1
            {
                return Err(Status::failed_precondition("Versions are append-only"));
            }
            if let Some(n) = body.get("promoted")
                && !(1..=versions.len() as u64).contains(&n.as_u64().ok_or_else(invalid)?)
            {
                return Err(invalid());
            }
            let latest = versions.last().ok_or_else(invalid)?;
            if versions.len() > previous.len() {
                launch::bindings(latest)?;
                access::validate(latest)?;
                pwa::validate(latest)?;
                appearance::validate(latest)?;
                shells::validate_entry(
                    latest["shellId"].as_str().ok_or_else(invalid)?,
                    latest["entry"].as_str().ok_or_else(invalid)?,
                )?;
            }
            validate_items(&latest["files"], true)?;
            let files = latest["files"].as_array().ok_or_else(invalid)?;
            if !latest["entry"].is_string() || !files.iter().any(|f| f["path"] == latest["entry"]) {
                return Err(invalid());
            }
        }
        DocumentKind::Store => {
            if !body["name"].is_string()
                || !matches!(body["kind"].as_str(), Some("objects" | "relational"))
                || old.is_some_and(|v| v["kind"] != body["kind"])
            {
                return Err(invalid());
            }
            validate_items(&body["items"], body["kind"] == "objects")?;
        }
        DocumentKind::Connection => {
            if !body["endpoint"].is_string()
                || !body["displayName"].is_string()
                || body
                    .get("forceDcr")
                    .is_some_and(|value| !value.is_boolean())
            {
                return Err(invalid());
            }
        }
        DocumentKind::Unspecified => return Err(invalid()),
    }
    Ok(())
}

#[tonic::async_trait]
impl StorageService for Storage {
    async fn list_documents(
        &self,
        req: Request<ListDocumentsRequest>,
    ) -> Result<Response<ListDocumentsResponse>, Status> {
        if req.get_ref().kind() == DocumentKind::Store {
            return Err(Status::permission_denied("Use StoreService"));
        }
        let rows = sqlx::query_as::<_, (String, i32, String)>(
            "SELECT id::text, revision, body::text FROM documents
             WHERE owner_id = $1 AND kind = $2 AND can_access(principal,acl,$3,CASE kind WHEN 'artifact' THEN 'edit' ELSE 'owner' END) ORDER BY updated_at DESC, id",
        )
        .bind(OWNER)
        .bind(kind_name(req.get_ref().kind())?)
        .bind(access::actor())
        .fetch_all(&self.db)
        .await
        .map_err(internal)?;
        let documents = rows
            .into_iter()
            .map(|(id, revision, json)| Document {
                id,
                revision: revision as u32,
                json,
            })
            .collect();
        Ok(Response::new(ListDocumentsResponse { documents }))
    }

    async fn write_document(
        &self,
        req: Request<WriteDocumentRequest>,
    ) -> Result<Response<WriteDocumentResponse>, Status> {
        let req = req.into_inner();
        let kind = kind_name(req.kind())?;
        let mut tx = self.db.begin().await.map_err(internal)?;
        let actor = access::actor();
        let trusted = kind == "store" && access::internal_store();
        let denied = || Status::permission_denied("Access denied");
        if actor.is_empty() || ((actor == "public" || kind == "store") && !trusted) {
            return Err(denied());
        }
        let current = sqlx::query_as::<_, (i32, Value,bool,String)>(
            "SELECT revision, CASE WHEN revision=$6 THEN body ELSE 'null'::jsonb END, can_access(principal,acl,$4,$5),principal FROM documents WHERE owner_id=$1 AND kind=$2 AND id=$3::text::uuid FOR UPDATE"
        ).bind(OWNER).bind(kind).bind(&req.id).bind(&actor).bind(if kind=="artifact" && req.json.is_some(){"edit"}else{"owner"}).bind(i64::from(req.expected_revision)).fetch_optional(&mut *tx).await.map_err(internal)?;
        if !trusted && current.as_ref().is_some_and(|r| !r.2) {
            return Err(denied());
        }
        let stale = || Status::aborted("Changed elsewhere. Reload before saving.");
        if current.as_ref().map_or(0, |r| r.0 as u32) != req.expected_revision {
            return Err(stale());
        }
        let old = current.as_ref().map(|r| &r.1);
        let revision = if let Some(json) = &req.json {
            let body: Value =
                serde_json::from_str(json).map_err(|_| Status::invalid_argument("Invalid JSON"))?;
            validate(req.kind(), old, &body)?;
            if kind == "artifact" && body.get("originId") != old.and_then(|v| v.get("originId")) {
                if current.as_ref().is_some_and(|r| r.3 != actor) {
                    return Err(denied());
                }
                if let Some(id)=body["originId"].as_str().filter(|s|!s.is_empty())
                    && !sqlx::query_scalar::<_,bool>("SELECT EXISTS(SELECT FROM origins WHERE id=$1::text::uuid AND principal=$2)")
                        .bind(id).bind(&actor).fetch_one(&mut *tx).await.map_err(internal)?{return Err(denied())}
            }
            if kind == "artifact" {
                let files = &body["versions"].as_array().unwrap().last().unwrap()["files"];
                for file in files.as_array().ok_or_else(denied)? {
                    let hash = file["data"]["sha256"].as_str().ok_or_else(denied)?;
                    if !access::blob_allowed(&mut tx, &actor, hash).await? {
                        return Err(denied());
                    }
                }
            }
            let query = if old.is_some() {
                "UPDATE documents SET body=$4, revision=revision+1, updated_at=now()
                 WHERE owner_id=$1 AND kind=$2 AND id=$3::text::uuid AND $5::text<>'' RETURNING revision"
            } else {
                "INSERT INTO documents (owner_id,kind,id,body,principal) VALUES ($1,$2,$3::text::uuid,$4,$5) RETURNING revision"
            };
            sqlx::query_scalar::<_, i32>(query)
                .bind(OWNER)
                .bind(kind)
                .bind(&req.id)
                .bind(body)
                .bind(&actor)
                .fetch_one(&mut *tx)
                .await
                .map_err(
                    |err| match err.as_database_error().and_then(|e| e.constraint()) {
                        Some("store_name") => {
                            Status::already_exists("A store with that name already exists.")
                        }
                        Some("documents_pkey") => stale(),
                        Some("documents_origin_id_key") => {
                            Status::already_exists("Origin already in use")
                        }
                        Some("documents_origin_id_fkey") => {
                            Status::invalid_argument("Unknown origin")
                        }
                        _ => internal(err),
                    },
                )? as u32
        } else {
            let body = old.ok_or_else(stale)?;
            if kind == "artifact" {
                let id = uuid::Uuid::parse_str(&req.id).map_err(|_| stale())?;
                if sqlx::query_scalar::<_,bool>("SELECT EXISTS(SELECT FROM artifact_imports WHERE dependency=$1 AND consumer<>$1)")
                    .bind(id).fetch_one(&mut *tx).await.map_err(internal)? {
                    return Err(Status::failed_precondition("Another artifact imports this artifact."));
                }
                for stmt in [
                    "DELETE FROM artifact_imports WHERE consumer=$1",
                    "DELETE FROM promotions WHERE artifact_id=$1",
                    "DELETE FROM builds WHERE artifact_id=$1",
                ] {
                    sqlx::query(stmt)
                        .bind(id)
                        .execute(&mut *tx)
                        .await
                        .map_err(internal)?;
                }
            }
            if req.kind() == DocumentKind::Store
                && body["items"].as_array().is_some_and(|v| !v.is_empty())
            {
                return Err(Status::failed_precondition(
                    "Only empty stores can be removed.",
                ));
            }
            sqlx::query(
                "DELETE FROM documents WHERE owner_id=$1 AND kind=$2 AND id=$3::text::uuid",
            )
            .bind(OWNER)
            .bind(kind)
            .bind(&req.id)
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
            0
        };
        if kind == "artifact" && req.json.is_some() {
            graph::validate_latest(&mut tx, &req.id)
                .await
                .map_err(|e| Status::invalid_argument(e.to_string()))?;
        }
        tx.commit().await.map_err(internal)?;
        Ok(Response::new(WriteDocumentResponse { revision }))
    }

    async fn put_blob(
        &self,
        req: Request<PutBlobRequest>,
    ) -> Result<Response<PutBlobResponse>, Status> {
        let data = req.into_inner().data;
        let sha256 = format!("{:x}", Sha256::digest(&data));
        self.blobs
            .put(&format!("{OWNER}/{sha256}").into(), data.into())
            .await
            .map_err(internal)?;
        if !access::internal_store() {
            sqlx::query(
                "INSERT INTO blob_uploads(principal,hash) VALUES($1,$2) ON CONFLICT DO NOTHING",
            )
            .bind(access::actor())
            .bind(&sha256)
            .execute(&self.db)
            .await
            .map_err(internal)?;
        }
        Ok(Response::new(PutBlobResponse { sha256 }))
    }

    async fn get_blob(
        &self,
        req: Request<GetBlobRequest>,
    ) -> Result<Response<GetBlobResponse>, Status> {
        let hash = req.into_inner().sha256;
        if !valid_hash(&hash) {
            return Err(Status::invalid_argument("Invalid SHA-256"));
        }
        if !access::internal_store()
            && !access::blob_allowed(
                &mut *self.db.acquire().await.map_err(internal)?,
                &access::actor(),
                &hash,
            )
            .await?
        {
            return Err(Status::not_found("Blob not found"));
        }
        let object = self
            .blobs
            .get(&format!("{OWNER}/{hash}").into())
            .await
            .map_err(internal)?;
        let data = object.bytes().await.map_err(internal)?.to_vec();
        Ok(Response::new(GetBlobResponse { data }))
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    if env::args().nth(1).as_deref() == Some("runtime-ready") {
        tokio::net::TcpStream::connect(runtime_sidecar::ADDRESS).await?;
        return Ok(());
    }
    if env::args().nth(1).as_deref() == Some("runtime-sidecar") {
        return runtime_sidecar::serve().await;
    }
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let db = PgPool::connect(&env::var("DATABASE_URL")?).await?;
    Migrator::new(Path::new("migrations"))
        .await?
        .run(&db)
        .await?;
    let blobs = AmazonS3Builder::from_env()
        .with_endpoint(env::var("AWS_ENDPOINT")?)
        .with_allow_http(true)
        .with_region(env::var("AWS_REGION").unwrap_or_else(|_| "garage".into()))
        .with_bucket_name(env::var("BUCKET_NAME").unwrap_or_else(|_| "artifacts".into()))
        .build()?;
    let blobs = std::sync::Arc::new(blobs);
    if env::args().nth(1).as_deref() == Some("builder") {
        return worker::run(db, blobs).await;
    }
    let storage = Storage {
        changes: bridge::changes(&db).await?,
        db: db.clone(),
        blobs: blobs.clone(),
    };
    let service = StorageServiceServer::new(storage.clone())
        .max_decoding_message_size(LIMIT)
        .max_encoding_message_size(LIMIT);
    let oauth = oauth::Service::new(db.clone())?;
    let runtime = bridge::Service(storage.clone(), oauth.clone());
    push::init(db.clone()).await?;
    tokio::spawn(rules::run(db.clone()));
    tokio::spawn(remote_events::run(storage.clone(), oauth.clone()));
    let app = Routes::new(service)
        .add_service(
            store_service_server::StoreServiceServer::new(stores::Service(storage.clone()))
                .max_decoding_message_size(LIMIT)
                .max_encoding_message_size(LIMIT),
        )
        .add_service(
            bridge_service_server::BridgeServiceServer::new(bridge::Service(
                storage.clone(),
                oauth.clone(),
            ))
            .max_decoding_message_size(LIMIT)
            .max_encoding_message_size(MCP_RESPONSE_LIMIT),
        )
        .add_service(connection_service_server::ConnectionServiceServer::new(
            oauth.clone(),
        ))
        .add_service(artifact_service_server::ArtifactServiceServer::new(
            shells::Catalog(db.clone()),
        ))
        .add_service(build_service_server::BuildServiceServer::new(
            builds::Service(db.clone()),
        ))
        .into_axum_router()
        .layer(tonic_web::GrpcWebLayer::new())
        .route(
            "/oauth/callback",
            axum::routing::get(oauth::callback).with_state(oauth.clone()),
        )
        .merge(access::routes(db.clone()))
        .merge(rules::routes(db.clone()))
        .layer(axum::middleware::from_fn_with_state(
            db.clone(),
            access::guard,
        ))
        .merge(
            axum::Router::new()
                .route_service("/mcp", mcp::service(storage))
                .layer(axum::middleware::from_fn_with_state(
                    db.clone(),
                    access::agent,
                )),
        )
        .merge(endpoints::routes(runtime.clone()))
        .merge(identity::routes(db.clone()))
        .merge(authorization::routes(db.clone()).layer(axum::Extension(runtime.clone())))
        .merge(handoff::routes(db.clone()))
        .route(
            "/oauth/client-metadata.json",
            axum::routing::get(|| async { axum::Json(oauth::client_metadata()) }),
        )
        // Only plain files are compressed here, never sign-in answers.
        .nest_service(
            "/shells",
            axum::Router::new()
                .fallback_service(ServeDir::new("shells"))
                .layer(runtime::compression()),
        )
        .fallback_service(
            axum::Router::new()
                .fallback_service(ServeDir::new("dist").fallback(ServeFile::new("dist/index.html")))
                .layer(runtime::compression()),
        )
        .layer(axum::middleware::map_response(
            |mut response: axum::response::Response| async move {
                response.headers_mut().append(
                    axum::http::header::CONTENT_SECURITY_POLICY,
                    axum::http::HeaderValue::from_static("frame-ancestors 'none'"),
                );
                response
            },
        ));
    let listener = tokio::net::TcpListener::bind("0.0.0.0:8080").await?;
    let runtime_listener = tokio::net::TcpListener::bind("0.0.0.0:8081").await?;
    tokio::try_join!(runtime::serve(runtime, runtime_listener), async {
        axum::serve(listener, app)
            .await
            .map_err(anyhow::Error::from)
    })?;
    Ok(())
}
