use crate::{OWNER, internal, rpc::*};
use serde_json::Value;
use sqlx::PgPool;
use tonic::Status;
use uuid::Uuid;

#[derive(Clone, Copy)]
pub struct Lease<'a>(pub &'a PgPool, pub Option<&'a LaunchBinding>);

impl Lease<'_> {
    pub async fn check(self) -> Result<(), Status> {
        if let Some(key) = self.1 {
            let current:Option<(String,Uuid,Value)>=sqlx::query_as("SELECT l.actor,d.id,d.body->'versions'->(b.version-1)
                FROM launches l JOIN builds b ON b.id=l.build_id JOIN documents d ON d.id=b.artifact_id AND d.kind='artifact' AND d.origin_id=l.origin_id
                LEFT JOIN installations i ON i.id=l.installation_id
                WHERE l.owner_id=$1 AND l.id=$2::text::uuid AND l.expires_at>now()
                  AND can_access(d.principal,d.acl,l.actor,CASE WHEN i.id IS NULL THEN 'edit' ELSE 'view' END)
                  AND (i.id IS NULL OR i.paired AND i.expires_at>now() AND i.actor=l.actor)
                  AND (l.actor='public' OR EXISTS(SELECT FROM browser_sessions s WHERE s.token_hash=coalesce(l.browser_session,i.foreground_session) AND s.expires_at>now() AND s.user_id=l.actor))")
                .bind(OWNER).bind(&key.launch_id).fetch_optional(self.0).await.map_err(internal)?;
            let Some((actor, id, version)) = current else {
                return Err(Status::unauthenticated("LAUNCH_EXPIRED"));
            };
            if actor != "public" && !crate::consent::approved(self.0, &actor, id, &version).await {
                return Err(Status::unauthenticated("LAUNCH_EXPIRED"));
            }
        }
        Ok(())
    }
    pub async fn run<T>(self, work: impl Future<Output = Result<T, Status>>) -> Result<T, Status> {
        if self.1.is_none() {
            return work.await;
        }
        tokio::pin!(work);
        loop {
            tokio::select! {
                result=&mut work=>return result,
                _=tokio::time::sleep(std::time::Duration::from_secs(2))=>self.check().await?,
            }
        }
    }
}

pub fn bindings(version: &Value) -> Result<Vec<Binding>, Status> {
    let empty = Value::Array(vec![]);
    let rows = version.get("bindings").unwrap_or(&empty);
    let invalid = || Status::invalid_argument("Invalid or duplicate MCP binding");
    let mut aliases = std::collections::HashSet::new();
    let mut bindings = rows
        .as_array()
        .ok_or_else(invalid)?
        .iter()
        .map(|row| {
            let b: Binding = serde_json::from_value(row.clone()).map_err(|_| invalid())?;
            if b.alias.is_empty()
                || !b
                    .alias
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_-.".contains(&c))
                || !aliases.insert(b.alias.clone())
                || !crate::bridge::valid_constraints(&b)
                || (b.connection_id != "artifacts"
                    && !crate::endpoints::local(&b.connection_id)
                    && Uuid::parse_str(&b.connection_id).is_err())
                || b.operations
                    .iter()
                    .any(|v| *v == 0 || BridgeOperation::try_from(*v).is_err())
                || b.resource_prefixes
                    .iter()
                    .chain(&b.tools)
                    .any(|s| s.trim().is_empty())
            {
                return Err(invalid());
            }
            Ok(b)
        })
        .collect::<Result<Vec<_>, Status>>()?;
    for grant in
        crate::dependencies::grants(version).map_err(|e| Status::invalid_argument(e.to_string()))?
    {
        if !aliases.insert(grant.binding.alias.clone()) {
            return Err(invalid());
        }
        bindings.push(grant.binding);
    }
    Ok(bindings)
}

pub async fn open(
    db: &PgPool,
    req: LaunchArtifactRequest,
) -> Result<LaunchArtifactResponse, Status> {
    let id = Uuid::parse_str(&req.id).map_err(internal)?;
    crate::access::allowed(db, "artifact", id, "edit").await?;
    let version = req
        .version_id
        .map(|s| {
            s.parse::<i32>()
                .map_err(|_| Status::invalid_argument("Invalid version"))
        })
        .transpose()?;
    sqlx::query("DELETE FROM launches WHERE expires_at<=now()")
        .execute(db)
        .await
        .map_err(internal)?;
    let mut tx = db.begin().await.map_err(internal)?;
    let (build,origin_id,origin,snapshot):(Uuid,Uuid,String,Value)=sqlx::query_as(
        "SELECT b.id,o.id,o.origin,d.body->'versions'->(b.version-1)
         FROM documents d JOIN origins o ON d.origin_id=o.id JOIN builds b ON b.artifact_id=d.id
         LEFT JOIN promotions p ON p.artifact_id=d.id
         WHERE d.owner_id=$1 AND d.kind='artifact' AND d.id=$2::text::uuid AND b.status='succeeded' AND b.output IS NOT NULL
          AND b.shell_id <> 'mcp-v1'
          AND CASE WHEN $3::int IS NULL THEN b.id=p.active ELSE b.version=$3 END
         ORDER BY b.created_at DESC LIMIT 1 FOR SHARE OF d,o")
        .bind(OWNER).bind(req.id).bind(version).fetch_optional(&mut *tx).await.map_err(internal)?
        .ok_or_else(||Status::failed_precondition("Assign an origin and build this version before launching."))?;
    if !crate::consent::approved(db, &crate::access::actor(), id, &snapshot).await {
        return Err(Status::permission_denied(format!(
            "CONSENT_REQUIRED:{build}"
        )));
    }
    let mut bindings = bindings(&snapshot)?;
    for b in &mut bindings {
        b.connection_id.clear();
        b.tools.clear();
        b.constraints.clear();
        b.resource_prefixes.clear();
    }
    let (launch_id,seconds):(String,i64)=sqlx::query_as("INSERT INTO launches(owner_id,build_id,origin_id,actor,browser_session) VALUES ($1,$2,$3,$4,$5) RETURNING id::text,floor(extract(epoch from expires_at))::bigint")
        .bind(OWNER).bind(build).bind(origin_id).bind(crate::access::actor()).bind(crate::access::session()).fetch_one(&mut *tx).await.map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(LaunchArtifactResponse {
        iframe_url: crate::consent::preview_url(&origin, build, &launch_id),
        launch_id,
        bindings,
        build_id: build.to_string(),
        expires_at: Some(prost_types::Timestamp { seconds, nanos: 0 }),
    })
}

pub async fn close(db: &PgPool, id: String) -> Result<(), Status> {
    sqlx::query("DELETE FROM launches WHERE owner_id=$1 AND id=$2::text::uuid AND actor=$3")
        .bind(OWNER)
        .bind(id)
        .bind(crate::access::actor())
        .execute(db)
        .await
        .map_err(internal)?;
    Ok(())
}

pub async fn resolve(
    db: &PgPool,
    key: &LaunchBinding,
    method: &str,
    params: &Value,
) -> Result<Binding, Status> {
    Lease(db, Some(key)).check().await?;
    let (artifact,snapshot):(String,Value)=sqlx::query_as("SELECT d.id::text,d.body->'versions'->(b.version-1) FROM launches l JOIN builds b ON b.id=l.build_id
        JOIN documents d ON d.id=b.artifact_id AND d.origin_id=l.origin_id AND d.kind='artifact' AND d.owner_id=l.owner_id
        WHERE l.owner_id=$1 AND l.id=$2::text::uuid AND l.expires_at>now() AND l.actor=$3
          AND can_access(d.principal,d.acl,l.actor,CASE WHEN l.installation_id IS NULL THEN 'edit' ELSE 'view' END)")
        .bind(OWNER).bind(&key.launch_id).bind(crate::access::actor()).fetch_optional(db).await.map_err(internal)?
        .ok_or_else(||Status::unauthenticated("LAUNCH_EXPIRED"))?;
    let actor = crate::access::actor();
    let public = actor == "public";
    if public {
        if !crate::access::public_bindings(&snapshot)?
            .iter()
            .any(|b| b.alias == key.alias)
        {
            return Err(Status::permission_denied("BINDING_DENIED"));
        }
    } else if !crate::consent::approved(
        db,
        &actor,
        Uuid::parse_str(&artifact).map_err(internal)?,
        &snapshot,
    )
    .await
    {
        return Err(Status::permission_denied("Review access before launch"));
    }
    if let Some(grant) = crate::dependencies::grants(&snapshot)
        .map_err(internal)?
        .into_iter()
        .find(|g| g.binding.alias == key.alias)
    {
        if !grant.allows(&artifact, method, params) || grant.verify(db, &snapshot).await.is_err() {
            return Err(Status::permission_denied("BINDING_DENIED"));
        }
        return Ok(grant.binding);
    }
    (if public {
        crate::access::public_bindings(&snapshot)?
    } else {
        bindings(&snapshot)?
    })
    .into_iter()
    .find(|b| b.alias == key.alias)
    .ok_or_else(|| Status::permission_denied("BINDING_DENIED"))
}
