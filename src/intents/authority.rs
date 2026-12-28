use super::{Result, denied, identifier, invalid, only};
use crate::{OWNER, access, bridge, consent, events, internal, launch, rpc, stores};
use rpc::store_service_server::StoreService;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

fn store_id(v: &Value) -> Result<Uuid> {
    let raw = identifier(v)?;
    Uuid::parse_str(raw)
        .ok()
        .filter(|n| n.to_string() == raw)
        .ok_or_else(invalid)
}

pub(super) fn purpose<'a>(version: &'a Value, def: &Value) -> Result<&'a str> {
    let alias = def["server"].as_str().unwrap_or("artifacts");
    let binding = launch::bindings(version)?
        .into_iter()
        .find(|b| b.alias == alias && b.connection_id == "artifacts")
        .ok_or_else(denied)?;
    if let Some(task) = def.get("task") {
        only(task, &["storeId", "collection", "id"])?;
        store_id(&task["storeId"])?;
        let collection = identifier(&task["collection"])?;
        let id = identifier(&task["id"])?;
        bridge::authorize(
            &binding,
            "tools/call",
            &json!({"name":"get_record","arguments":{
            "storeId":task["storeId"],"key":{"collection":collection,"id":id}}}),
        )?;
    }
    if let Some(event) = def["trigger"].get("event") {
        only(event, &["name", "arguments"])?;
        let args = &event["arguments"];
        let name = identifier(&event["name"])?;
        events::validate(name, args)?;
        store_id(&args["storeId"])?;
        if name.starts_with("record.") {
            identifier(&args["collection"])?;
        }
        bridge::authorize(&binding, "events/stream", event)?;
    }
    version["access"]["purposes"][alias]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(denied)
}

pub(super) async fn conditions(db: &PgPool, actor: &str, def: &Value) -> Result<()> {
    access::as_actor(actor.to_owned(), async {
        if let Some(event) = def["trigger"].get("event") {
            access::allowed(
                db,
                "store",
                store_id(&event["arguments"]["storeId"])?,
                "view",
            )
            .await?;
        }
        if let Some(task) = def.get("task") {
            // Use the store's record and ancestor policy. GetRecord is database-only.
            let service = stores::Service(crate::Storage {
                db: db.clone(),
                changes: tokio::sync::broadcast::channel(1).0,
                blobs: std::sync::Arc::new(object_store::memory::InMemory::new()),
            });
            let request = rpc::GetRecordRequest {
                store_id: identifier(&task["storeId"])?.to_owned(),
                key: Some(rpc::RecordKey {
                    collection: identifier(&task["collection"])?.to_owned(),
                    id: identifier(&task["id"])?.to_owned(),
                }),
            };
            let record = service
                .get_record(tonic::Request::new(request))
                .await?
                .into_inner()
                .record
                .ok_or_else(denied)?;
            let fields: Value = serde_json::from_str(&record.fields_json).map_err(internal)?;
            match fields["completed"].as_bool() {
                Some(false) => (),
                Some(true) => return Err(tonic::Status::failed_precondition("Task completed")),
                None => return Err(denied()),
            }
        }
        Ok(())
    })
    .await
}

pub(super) async fn current(
    db: &PgPool,
    actor: &str,
    artifact: Uuid,
    def: &Value,
    granted: &str,
) -> Result<()> {
    let version:Value=sqlx::query_scalar("SELECT d.body->'versions'->(b.version-1)
        FROM documents d JOIN promotions p ON p.artifact_id=d.id JOIN builds b ON b.id=p.active AND b.artifact_id=d.id AND b.status='succeeded'
        JOIN users u ON u.id=$1 AND NOT u.suspended
        WHERE d.owner_id=$2 AND d.kind='artifact' AND d.id=$3 AND can_access(d.principal,d.acl,$1,'view')")
        .bind(actor).bind(OWNER).bind(artifact).fetch_optional(db).await.map_err(internal)?.ok_or_else(denied)?;
    if !crate::pwa::device_features(&version)
        || purpose(&version, def)? != granted
        || !consent::approved_checked(db, actor, artifact, &version)
            .await
            .map_err(|_| tonic::Status::unavailable("Consent lookup unavailable"))?
    {
        return Err(denied());
    }
    conditions(db, actor, def).await
}
