use std::time::Duration;

use sqlx::{PgConnection, PgPool, Postgres, Row, Transaction, postgres::PgRow};
use tonic::{Request, Response, Status, codegen::BoxStream};
use uuid::Uuid;

use crate::{
    OWNER, access, internal,
    rpc::{build_service_server::BuildService, *},
};

pub struct Service(pub PgPool);

fn caller() -> Result<String, Status> {
    let actor = access::actor();
    if matches!(actor.as_str(), "" | "public") {
        return Err(Status::unauthenticated("Sign in required"));
    }
    Ok(actor)
}

fn uuid(id: &str) -> Result<Uuid, Status> {
    Uuid::parse_str(id).map_err(|_| Status::invalid_argument("Invalid UUID"))
}

const BUILD: &str = "SELECT id::text, artifact_id::text, version, shell_id, digest, status,
    attempt, cached, error,
    to_char(created_at AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS created_at,
    coalesce(to_char(started_at AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"'),'') AS started_at,
    coalesce(to_char(finished_at AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"'),'') AS finished_at
    FROM builds";

fn build(row: PgRow) -> Build {
    Build {
        id: row.get("id"),
        artifact_id: row.get("artifact_id"),
        version: row.get("version"),
        shell_id: row.get("shell_id"),
        digest: row.get("digest"),
        status: row.get("status"),
        attempt: row.get("attempt"),
        cached: row.get("cached"),
        created_at: row.get("created_at"),
        started_at: row.get("started_at"),
        finished_at: row.get("finished_at"),
        error: row.get("error"),
    }
}

async fn get(db: &mut PgConnection, id: Uuid, actor: &str) -> Result<Build, Status> {
    sqlx::query(&format!(
        "{BUILD} WHERE id=$1 AND EXISTS (
        SELECT FROM documents d WHERE d.owner_id=$2 AND d.kind='artifact'
        AND d.id=builds.artifact_id AND can_access(d.principal,d.acl,$3,'edit'))"
    ))
    .bind(id)
    .bind(OWNER)
    .bind(actor)
    .map(build)
    .fetch_optional(db)
    .await
    .map_err(internal)?
    .ok_or_else(|| Status::not_found("Build not found"))
}

pub async fn promote(
    db: &PgPool,
    id: &str,
    version: i32,
    expected_revision: i32,
) -> Result<Build, Status> {
    request(db, id, version, false, Some(expected_revision)).await
}

async fn request(
    db: &PgPool,
    id: &str,
    version: i32,
    force: bool,
    revision: Option<i32>,
) -> Result<Build, Status> {
    let artifact = uuid(id)?;
    let actor = caller()?;
    let right = if revision.is_some() { "admin" } else { "edit" };
    access::allowed(db, "artifact", artifact, right).await?;
    if version < 1 {
        return Err(Status::invalid_argument("Version must be positive"));
    }
    let mut tx = db.begin().await.map_err(internal)?;
    let active = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT FROM users WHERE id=$1 AND NOT suspended
          AND (revoked_at IS NULL OR revoked_at<now()) FOR SHARE)",
    )
    .bind(&actor)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    if !active
        || (access::session().is_some()
            && !crate::identity::lock_session(&mut tx, &actor, access::session())
                .await
                .map_err(internal)?)
    {
        return Err(Status::unauthenticated("Account access revoked"));
    }
    // Serialize even the first request. Like worker completion, lock build before document.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
        .bind(artifact.to_string())
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    let existing: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM builds WHERE artifact_id=$1 AND version=$2
         AND status IN ('queued','running') AND actor=$3 FOR UPDATE",
    )
    .bind(artifact)
    .bind(version)
    .bind(&actor)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;
    let current: i32 = sqlx::query_scalar(
        "SELECT revision FROM documents WHERE owner_id=$1 AND kind='artifact' AND id=$2
         AND can_access(principal,acl,$3,$4) FOR UPDATE",
    )
    .bind(OWNER)
    .bind(artifact)
    .bind(&actor)
    .bind(right)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?
    .ok_or_else(|| Status::not_found("Artifact not found"))?;
    if revision.is_some_and(|r| r != current) {
        return Err(Status::aborted(
            "Changed elsewhere. Reload before promoting.",
        ));
    }
    let graph = crate::graph::resolve(&mut tx, artifact, version, &actor)
        .await
        .map_err(|e| {
            if e.is::<sqlx::Error>() {
                internal(e)
            } else {
                Status::failed_precondition(e.to_string())
            }
        })?;
    let build_id = match existing {
        Some(id) => id,
        None => {
            let cached: Option<String> = if force
                || graph
                    .modules
                    .values()
                    .any(|m| m.files.contains_key("artifact.json"))
            {
                None
            } else {
                sqlx::query_scalar(
                    "SELECT output FROM builds WHERE digest=$1 AND artifact_id=$2 AND status='succeeded'
                     AND output IS NOT NULL ORDER BY finished_at DESC LIMIT 1",
                )
                .bind(&graph.digest)
                .bind(artifact)
                .fetch_optional(&mut *tx)
                .await
                .map_err(internal)?
            };
            let id: Uuid = sqlx::query_scalar(
                "INSERT INTO builds (artifact_id, version, shell_id, digest, output, cached, status, finished_at, actor)
                 VALUES ($1,$2,$3,$4,$5,$6,CASE WHEN $6 THEN 'succeeded' ELSE 'queued' END,
                         CASE WHEN $6 THEN now() END,$7) RETURNING id"
            ).bind(artifact).bind(version).bind(graph.shell_id).bind(graph.digest)
                .bind(&cached).bind(cached.is_some()).bind(&actor).fetch_one(&mut *tx).await.map_err(internal)?;
            if cached.is_some() {
                sqlx::query("INSERT INTO build_logs(build_id,attempt,stream,content)
                    VALUES ($1,0,'system','Cache hit. Reused a completed bundle without running the compiler.')")
                    .bind(id).execute(&mut *tx).await.map_err(internal)?;
            }
            id
        }
    };
    let result = get(&mut tx, build_id, &actor).await?;
    if revision.is_some() {
        sqlx::query(
            "INSERT INTO promotions (artifact_id,pending) VALUES ($1,$2)
             ON CONFLICT (artifact_id) DO UPDATE SET pending=excluded.pending",
        )
        .bind(artifact)
        .bind(build_id)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
        if result.status == "succeeded" {
            activate(&mut tx, build_id, &actor)
                .await
                .map_err(internal)?;
        }
    }
    tx.commit().await.map_err(internal)?;
    Ok(result)
}

pub async fn activate(
    tx: &mut Transaction<'_, Postgres>,
    build_id: Uuid,
    actor: &str,
) -> Result<(), sqlx::Error> {
    let target: Option<(Uuid, i32)> = sqlx::query_as(
        "SELECT d.id,b.version FROM builds b JOIN documents d ON d.id=b.artifact_id
         WHERE b.id=$1 AND b.status='succeeded' AND d.owner_id=$2 AND d.kind='artifact'
         AND can_access(d.principal,d.acl,$3,'admin')
         FOR UPDATE OF d",
    )
    .bind(build_id)
    .bind(OWNER)
    .bind(actor)
    .fetch_optional(&mut **tx)
    .await?;
    if let Some((id, version)) = target {
        sqlx::query(
            "WITH activated AS (
                UPDATE promotions SET active=pending, pending=NULL
                WHERE artifact_id=$1 AND pending=$2 RETURNING artifact_id
             )
             UPDATE documents SET body=jsonb_set(body,'{promoted}',to_jsonb($3::int)),
                    revision=revision+1, updated_at=now()
             FROM activated WHERE id=activated.artifact_id AND owner_id=$4 AND kind='artifact'",
        )
        .bind(id)
        .bind(build_id)
        .bind(version)
        .bind(OWNER)
        .execute(&mut **tx)
        .await?;
    } else {
        sqlx::query("UPDATE promotions SET pending=NULL WHERE pending=$1")
            .bind(build_id)
            .execute(&mut **tx)
            .await?;
    }
    Ok(())
}

fn normalize_origin(value: &str) -> Result<String, Status> {
    let invalid = || Status::invalid_argument("Expected an HTTP or HTTPS origin without a path");
    let value = value.trim();
    let (_, authority) = value.split_once("://").ok_or_else(invalid)?;
    if authority.trim_end_matches('/').is_empty()
        || authority
            .strip_suffix('/')
            .unwrap_or(authority)
            .contains(['/', '\\', '@', '?', '#', '*'])
        || value.chars().any(char::is_whitespace)
    {
        return Err(invalid());
    }
    let url = url::Url::parse(value).map_err(|_| invalid())?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none_or(|host| host.contains('*'))
    {
        return Err(invalid());
    }
    Ok(url.origin().ascii_serialization())
}

const ORIGIN: &str = "SELECT o.id::text, o.origin, coalesce(d.id::text,'') AS artifact_id
    FROM origins o LEFT JOIN documents d ON d.origin_id=o.id AND d.kind='artifact' AND d.owner_id=$1
    AND d.principal=o.principal WHERE o.principal=$2";

fn origin(row: PgRow) -> Origin {
    Origin {
        id: row.get("id"),
        origin: row.get("origin"),
        artifact_id: row.get("artifact_id"),
    }
}

#[tonic::async_trait]
impl BuildService for Service {
    async fn request_build(
        &self,
        req: Request<RequestBuildRequest>,
    ) -> Result<Response<RequestBuildResponse>, Status> {
        let req = req.into_inner();
        let build = request(&self.0, &req.artifact_id, req.version, req.force, None).await?;
        Ok(Response::new(RequestBuildResponse { build: Some(build) }))
    }

    async fn get_build(
        &self,
        req: Request<GetBuildRequest>,
    ) -> Result<Response<GetBuildResponse>, Status> {
        let id = uuid(&req.into_inner().id)?;
        let actor = caller()?;
        let build = get(&mut *self.0.acquire().await.map_err(internal)?, id, &actor).await?;
        Ok(Response::new(GetBuildResponse { build: Some(build) }))
    }

    async fn list_builds(
        &self,
        req: Request<ListBuildsRequest>,
    ) -> Result<Response<ListBuildsResponse>, Status> {
        let req = req.into_inner();
        let artifact = uuid(&req.artifact_id)?;
        let actor = caller()?;
        let cursor = (!req.cursor.is_empty())
            .then(|| uuid(&req.cursor))
            .transpose()?;
        let mut tx = self.0.begin().await.map_err(internal)?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
        sqlx::query(
            "SELECT 1 FROM documents WHERE owner_id=$1 AND kind='artifact'
            AND id=$2 AND can_access(principal,acl,$3,'edit')",
        )
        .bind(OWNER)
        .bind(artifact)
        .bind(actor)
        .fetch_optional(&mut *tx)
        .await
        .map_err(internal)?
        .ok_or_else(|| Status::not_found("Artifact not found"))?;
        let mut builds = sqlx::query(&format!(
            "{BUILD} WHERE artifact_id=$1 AND ($2::uuid IS NULL OR (created_at,id) <
                (SELECT created_at,id FROM builds WHERE artifact_id=$1 AND id=$2))
             ORDER BY builds.created_at DESC, builds.id DESC LIMIT 51"
        ))
        .bind(artifact)
        .bind(cursor)
        .map(build)
        .fetch_all(&mut *tx)
        .await
        .map_err(internal)?;
        let next_cursor = if builds.len() > 50 {
            builds.pop();
            builds[49].id.clone()
        } else {
            String::new()
        };
        let (active_id, pending_id) = sqlx::query_as(
            "SELECT coalesce(active::text,''), coalesce(pending::text,'') FROM promotions WHERE artifact_id=$1"
        ).bind(artifact).fetch_optional(&mut *tx).await.map_err(internal)?.unwrap_or_default();
        tx.commit().await.map_err(internal)?;
        Ok(Response::new(ListBuildsResponse {
            builds,
            active_id,
            pending_id,
            next_cursor,
        }))
    }

    async fn get_build_logs(
        &self,
        req: Request<GetBuildLogsRequest>,
    ) -> Result<Response<GetBuildLogsResponse>, Status> {
        let req = req.into_inner();
        let id = uuid(&req.id)?;
        let actor = caller()?;
        let mut tx = self.0.begin().await.map_err(internal)?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
        get(&mut tx, id, &actor).await?;
        let mut logs = sqlx::query(
            "SELECT seq, attempt, stream, content,
             to_char(created_at AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS created_at
             FROM build_logs WHERE build_id=$1 AND seq>$2 ORDER BY seq LIMIT 101"
        ).bind(id).bind(req.after).map(|row: PgRow| BuildLog {
            seq: row.get("seq"), attempt: row.get("attempt"), stream: row.get("stream"),
            content: row.get("content"), created_at: row.get("created_at")
        }).fetch_all(&mut *tx).await.map_err(internal)?;
        tx.commit().await.map_err(internal)?;
        let more = logs.len() > 100;
        logs.truncate(100);
        Ok(Response::new(GetBuildLogsResponse { logs, more }))
    }

    async fn watch_build(
        &self,
        req: Request<WatchBuildRequest>,
    ) -> Result<Response<BoxStream<WatchBuildResponse>>, Status> {
        let id = uuid(&req.into_inner().id)?;
        let db = self.0.clone();
        let actor = caller()?;
        Ok(Response::new(Box::pin(async_stream::try_stream! {
            let mut last = None;
            loop {
                let current = get(&mut *db.acquire().await.map_err(internal)?, id, &actor).await?;
                let done = !matches!(current.status.as_str(), "queued" | "running");
                if last.as_ref() != Some(&current) {
                    last = Some(current);
                    yield WatchBuildResponse { build: last.clone() };
                }
                if done { break; }
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        })))
    }

    async fn cancel_build(
        &self,
        req: Request<CancelBuildRequest>,
    ) -> Result<Response<CancelBuildResponse>, Status> {
        let id = uuid(&req.into_inner().id)?;
        let actor = caller()?;
        let mut tx = self.0.begin().await.map_err(internal)?;
        let status: String = sqlx::query_scalar("SELECT b.status FROM builds b
            JOIN documents d ON d.id=b.artifact_id AND d.owner_id=$2 AND d.kind='artifact'
            WHERE b.id=$1 AND can_access(d.principal,d.acl,$3,'edit') FOR UPDATE OF b FOR SHARE OF d")
            .bind(id)
            .bind(OWNER)
            .bind(actor)
            .fetch_optional(&mut *tx)
            .await
            .map_err(internal)?
            .ok_or_else(|| Status::not_found("Build not found"))?;
        match status.as_str() {
            "queued" | "running" => {
                sqlx::query("UPDATE builds SET status='cancelled', finished_at=now() WHERE id=$1")
                    .bind(id)
                    .execute(&mut *tx)
                    .await
                    .map_err(internal)?;
                sqlx::query("UPDATE promotions SET pending=NULL WHERE pending=$1")
                    .bind(id)
                    .execute(&mut *tx)
                    .await
                    .map_err(internal)?;
            }
            "cancelled" => {}
            _ => return Err(Status::failed_precondition("Build already finished")),
        }
        tx.commit().await.map_err(internal)?;
        Ok(Response::new(CancelBuildResponse {}))
    }

    async fn list_origins(
        &self,
        _: Request<ListOriginsRequest>,
    ) -> Result<Response<ListOriginsResponse>, Status> {
        let origins = sqlx::query(&format!("{ORIGIN} ORDER BY o.origin"))
            .bind(OWNER)
            .bind(caller()?)
            .map(origin)
            .fetch_all(&self.0)
            .await
            .map_err(internal)?;
        Ok(Response::new(ListOriginsResponse { origins }))
    }

    async fn save_origin(
        &self,
        req: Request<SaveOriginRequest>,
    ) -> Result<Response<SaveOriginResponse>, Status> {
        let req = req.into_inner();
        let value = normalize_origin(&req.origin)?;
        let actor = caller()?;
        let mut tx = self.0.begin().await.map_err(internal)?;
        let query = if req.id.is_empty() {
            sqlx::query_scalar("INSERT INTO origins (origin,principal) VALUES ($1,$2) RETURNING id")
                .bind(value)
                .bind(&actor)
        } else {
            sqlx::query_scalar(
                "UPDATE origins SET origin=$1 WHERE id=$2 AND principal=$3 RETURNING id",
            )
            .bind(value)
            .bind(uuid(&req.id)?)
            .bind(&actor)
        };
        let id: Uuid = query
            .fetch_optional(&mut *tx)
            .await
            .map_err(|e| {
                if e.as_database_error()
                    .is_some_and(|e| e.is_unique_violation())
                {
                    Status::already_exists("Origin authority already registered")
                } else {
                    internal(e)
                }
            })?
            .ok_or_else(|| Status::not_found("Origin not found"))?;
        let saved = sqlx::query(&format!("{ORIGIN} AND o.id=$3"))
            .bind(OWNER)
            .bind(actor)
            .bind(id)
            .map(origin)
            .fetch_one(&mut *tx)
            .await
            .map_err(internal)?;
        tx.commit().await.map_err(internal)?;
        Ok(Response::new(SaveOriginResponse {
            origin: Some(saved),
        }))
    }

    async fn delete_origin(
        &self,
        req: Request<DeleteOriginRequest>,
    ) -> Result<Response<DeleteOriginResponse>, Status> {
        let result = sqlx::query("DELETE FROM origins WHERE id=$1 AND principal=$2")
            .bind(uuid(&req.into_inner().id)?)
            .bind(caller()?)
            .execute(&self.0)
            .await
            .map_err(|e| {
                if e.as_database_error()
                    .is_some_and(|e| e.is_foreign_key_violation())
                {
                    Status::failed_precondition("Origin assigned to an artifact")
                } else {
                    internal(e)
                }
            })?;
        if result.rows_affected() == 0 {
            return Err(Status::not_found("Origin not found"));
        }
        Ok(Response::new(DeleteOriginResponse {}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn unauthenticated_and_public_requests_never_reach_the_queue_or_origins() {
        let pool = PgPool::connect_lazy("postgres://localhost/unused").unwrap();
        pool.close().await;
        let service = Service(pool);
        let id = Uuid::new_v4().to_string();
        for actor in ["", "public"] {
            access::as_actor(actor.into(), async {
                let denied = tonic::Code::Unauthenticated;
                assert_eq!(
                    request(&service.0, &id, 1, false, None)
                        .await
                        .unwrap_err()
                        .code(),
                    denied
                );
                assert_eq!(
                    promote(&service.0, &id, 1, 1).await.unwrap_err().code(),
                    denied
                );
                let req = Request::new(SaveOriginRequest {
                    origin: "https://app.example.org".into(),
                    ..Default::default()
                });
                assert_eq!(service.save_origin(req).await.unwrap_err().code(), denied);
                let req = Request::new(WatchBuildRequest { id: id.clone() });
                assert_eq!(service.watch_build(req).await.err().unwrap().code(), denied);
            })
            .await;
        }
    }
}
