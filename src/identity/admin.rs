use super::{legacy_subject, origin, session_hash};
use axum::{
    Json,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
};
use serde::{Deserialize, Serialize};
use sqlx::{PgConnection, PgPool};
use std::env;

#[cfg(test)]
mod tests;

#[derive(Serialize)]
struct Account {
    id: String,
    name: String,
    admin: bool,
    suspended: bool,
    revision: i32,
    sessions: i64,
    grants: i64,
}

#[derive(Serialize)]
pub(super) struct Directory {
    me: String,
    users: Vec<Account>,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Action {
    Promote,
    Demote,
    Suspend,
    Reactivate,
    Revoke,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Change {
    action: Action,
    revision: i32,
}

// Serialize bootstrap and account changes before checking the caller and last admin.
pub(super) async fn lock(db: &mut PgConnection) -> sqlx::Result<()> {
    sqlx::query("SELECT pg_advisory_xact_lock(20261227,20)")
        .execute(db)
        .await?;
    Ok(())
}

pub(super) async fn bootstrap(db: &mut PgConnection, id: &str, issuer: &str) -> sqlx::Result<()> {
    sqlx::query(
        "WITH first_admin AS (
            UPDATE users SET platform_admin=true, account_revision=account_revision+1
            WHERE id=$1 AND issuer=$2 AND NOT suspended AND NOT EXISTS (
                SELECT FROM users WHERE issuer=$2 AND platform_admin AND NOT suspended
                  AND (id<>'default' OR subject=$3))
            RETURNING account_revision)
         INSERT INTO account_audit(actor,target,action,revision)
         SELECT $1,$1,'bootstrap',account_revision FROM first_admin",
    )
    .bind(id)
    .bind(issuer)
    .bind(legacy_subject())
    .execute(db)
    .await?;
    Ok(())
}

fn unavailable(_: sqlx::Error) -> StatusCode {
    StatusCode::SERVICE_UNAVAILABLE
}

async fn authorize(
    db: &mut PgConnection,
    headers: &HeaderMap,
    issuer: &str,
) -> Result<String, StatusCode> {
    let hash = session_hash(headers).ok_or(StatusCode::FORBIDDEN)?;
    sqlx::query_scalar(
        "SELECT u.id FROM browser_sessions s JOIN users u ON s.user_id=u.id
         WHERE s.token_hash=$1 AND s.origin=$2 AND s.expires_at>clock_timestamp()
           AND u.issuer=$3 AND (u.id<>'default' OR u.subject=$4)
           AND u.platform_admin AND NOT u.suspended FOR SHARE OF s,u",
    )
    .bind(hash)
    .bind(origin())
    .bind(issuer)
    .bind(legacy_subject())
    .fetch_optional(db)
    .await
    .map_err(unavailable)?
    .ok_or(StatusCode::FORBIDDEN)
}

pub(super) async fn list(
    State(db): State<PgPool>,
    headers: HeaderMap,
) -> Result<Json<Directory>, StatusCode> {
    let issuer = env::var("OIDC_ISSUER").map_err(|_| StatusCode::FORBIDDEN)?;
    let mut tx = db.begin().await.map_err(unavailable)?;
    let me = authorize(&mut tx, &headers, &issuer).await?;
    let users = sqlx::query_as(
        "SELECT id,name,platform_admin,suspended,account_revision,
           (SELECT count(*) FROM browser_sessions WHERE user_id=u.id AND expires_at>now()),
           (SELECT count(*) FROM mcp_grants WHERE user_id=u.id AND expires_at>now() AND access_hash IS NOT NULL)
         FROM users u WHERE issuer=$1 AND (id<>'default' OR subject=$2) ORDER BY lower(name),id",
    )
    .bind(issuer)
    .bind(legacy_subject())
    .fetch_all(&mut *tx)
    .await
    .map_err(unavailable)?
    .into_iter()
    .map(|(id,name,admin,suspended,revision,sessions,grants)| Account {
        id,name,admin,suspended,revision,sessions,grants
    })
    .collect();
    tx.commit().await.map_err(unavailable)?;
    Ok(Json(Directory { me, users }))
}

pub(super) async fn change(
    State(db): State<PgPool>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(input): Json<Change>,
) -> Result<StatusCode, StatusCode> {
    let issuer = env::var("OIDC_ISSUER").map_err(|_| StatusCode::FORBIDDEN)?;
    let mut tx = db.begin().await.map_err(unavailable)?;
    lock(&mut tx).await.map_err(unavailable)?;
    let actor = authorize(&mut tx, &headers, &issuer).await?;
    let (admin, suspended, revision): (bool, bool, i32) = sqlx::query_as(
        "SELECT platform_admin,suspended,account_revision FROM users
         WHERE id=$1 AND issuer=$2 AND (id<>'default' OR subject=$3) FOR UPDATE",
    )
    .bind(&id)
    .bind(&issuer)
    .bind(legacy_subject())
    .fetch_optional(&mut *tx)
    .await
    .map_err(unavailable)?
    .ok_or(StatusCode::NOT_FOUND)?;
    if revision != input.revision {
        return Err(StatusCode::CONFLICT);
    }
    let (role, paused, action) = match input.action {
        Action::Promote if !admin && !suspended => (true, false, "promote"),
        Action::Demote if admin => (false, suspended, "demote"),
        Action::Suspend if !suspended => (admin, true, "suspend"),
        Action::Reactivate if suspended => (admin, false, "reactivate"),
        Action::Revoke => (admin, suspended, "revoke"),
        _ => return Err(StatusCode::CONFLICT),
    };
    if admin && !suspended && (!role || paused) {
        let another: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT FROM users WHERE id<>$1 AND issuer=$2 AND platform_admin
             AND NOT suspended AND (id<>'default' OR subject=$3))",
        )
        .bind(&id)
        .bind(issuer)
        .bind(legacy_subject())
        .fetch_one(&mut *tx)
        .await
        .map_err(unavailable)?;
        if !another {
            return Err(StatusCode::CONFLICT);
        }
    }
    let revoke = matches!(input.action, Action::Suspend | Action::Revoke);
    if revoke {
        revoke_access(&mut tx, &id).await.map_err(unavailable)?;
    }
    sqlx::query(
        "WITH changed AS (
           UPDATE users SET platform_admin=$2,suspended=$3,account_revision=account_revision+1,
             revoked_at=CASE WHEN $4 THEN clock_timestamp() ELSE revoked_at END
           WHERE id=$1 RETURNING account_revision)
         INSERT INTO account_audit(actor,target,action,revision)
         SELECT $5,$1,$6,account_revision FROM changed",
    )
    .bind(id)
    .bind(role)
    .bind(paused)
    .bind(revoke || matches!(input.action, Action::Reactivate))
    .bind(actor)
    .bind(action)
    .execute(&mut *tx)
    .await
    .map_err(unavailable)?;
    tx.commit().await.map_err(unavailable)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn revoke_access(db: &mut PgConnection, id: &str) -> sqlx::Result<()> {
    for statement in [
        "DELETE FROM browser_sessions WHERE user_id=$1",
        "DELETE FROM mcp_grants WHERE user_id=$1",
        "DELETE FROM runtime_handoffs WHERE actor=$1 OR expected_actor=$1",
        "DELETE FROM launches WHERE actor=$1",
        "DELETE FROM installations WHERE actor=$1",
        "DELETE FROM connection_oauth WHERE actor=$1",
        "WITH cancelled AS (
           UPDATE builds SET status='cancelled',finished_at=now(),error='Account access revoked'
           WHERE actor=$1 AND status IN ('queued','running') RETURNING id)
         UPDATE promotions SET pending=NULL WHERE pending IN (SELECT id FROM cancelled)",
        "UPDATE artifact_consents SET decision='revoked',updated_at=now() WHERE actor=$1 AND decision='approved'",
    ] {
        sqlx::query(statement).bind(id).execute(&mut *db).await?;
    }
    Ok(())
}
