mod catalog;
mod events;
mod http;
mod runner;
#[cfg(test)]
mod tests;
pub use http::routes;

tokio::task_local! {pub static GUEST: ();}

use crate::{
    OWNER, access,
    bridge::{self, Messages, Service},
    consent, internal, launch,
    rpc::{Binding, LaunchBinding},
};
use anyhow::{Context, ensure};
use futures::StreamExt;
use object_store::ObjectStore;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, sync::Arc};
use tonic::Status;
use uuid::Uuid;

type Files = BTreeMap<String, String>;
static LOADS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(8);
tokio::task_local! {static INVOCATION: Uuid;}
static STREAMS: std::sync::Mutex<Vec<(String, Uuid)>> = std::sync::Mutex::new(Vec::new());
struct Subscription(String, Uuid);
impl Subscription {
    fn acquire(actor: &str, id: Uuid) -> Result<Self> {
        let mut streams = STREAMS.lock().map_err(|_| denied())?;
        if streams.len() >= 64
            || streams.iter().filter(|(a, _)| a == actor).count() >= 8
            || streams.iter().filter(|(_, i)| *i == id).count() >= 24
        {
            return Err(Status::resource_exhausted("Event stream capacity reached"));
        }
        streams.push((actor.into(), id));
        Ok(Self(actor.into(), id))
    }
}
impl Drop for Subscription {
    fn drop(&mut self) {
        if let Ok(mut streams) = STREAMS.lock()
            && let Some(i) = streams
                .iter()
                .position(|(a, id)| *a == self.0 && *id == self.1)
        {
            streams.swap_remove(i);
        }
    }
}
pub(crate) fn enabled() -> bool {
    cfg!(test) || std::env::var("ARTIFACTS_ENDPOINTS").as_deref() == Ok("1")
}
type Result<T> = std::result::Result<T, Status>;

fn denied() -> Status {
    Status::permission_denied("Endpoint access denied")
}

pub fn local(id: &str) -> bool {
    id == "self"
        || id
            .strip_prefix("endpoint:")
            .is_some_and(|s| Uuid::parse_str(s).is_ok_and(|id| id.to_string() == s))
}

pub fn declared(v: &Value) -> bool {
    v["files"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|f| f["path"] == "artifact.json")
}

pub fn private(path: &str) -> bool {
    path == "artifact.json" || path.starts_with("server/") || path.starts_with("skills/")
}

async fn load(blobs: &Arc<dyn ObjectStore>, hashes: &Files) -> anyhow::Result<(Value, Files)> {
    let mut files = Files::new();
    let mut remaining = 1024 * 1024u64;
    for (path, hash) in hashes.iter().filter(|(p, _)| private(p)) {
        ensure!(
            files.len() < 128 && crate::valid_hash(hash),
            "Invalid server package"
        );
        let object = blobs.get(&format!("{OWNER}/{hash}").into()).await?;
        remaining = remaining
            .checked_sub(object.meta.size)
            .context("Server package exceeds 1 MiB")?;
        let data = object.bytes().await?;
        ensure!(
            format!("{:x}", Sha256::digest(&data)) == *hash,
            "Invalid server digest"
        );
        files.insert(path.clone(), String::from_utf8(data.to_vec())?);
    }
    Ok((catalog::validate(&files)?, files))
}

pub async fn validate(blobs: &Arc<dyn ObjectStore>, hashes: &Files) -> anyhow::Result<()> {
    ensure!(enabled(), "Endpoint execution is disabled");
    let (_, files) = load(blobs, hashes).await?;
    for (path, source) in files {
        if path.starts_with("server/") {
            runner::validate(&source).await?;
        }
    }
    Ok(())
}

async fn target(service: &Service, connection: &str, key: &LaunchBinding) -> Result<Uuid> {
    if connection == "self" {
        sqlx::query_scalar("SELECT b.artifact_id FROM launches l JOIN builds b ON b.id=l.build_id JOIN promotions p ON p.active=b.id WHERE l.id=$1 AND l.actor=$2 AND l.expires_at>now()")
            .bind(Uuid::parse_str(&key.launch_id).map_err(|_|denied())?).bind(access::actor()).fetch_optional(&service.0.db).await.map_err(internal)?.ok_or_else(denied)
    } else {
        connection
            .strip_prefix("endpoint:")
            .and_then(|s| s.parse().ok())
            .ok_or_else(denied)
    }
}

struct Host<'a> {
    service: &'a Service,
    actor: String,
    id: Uuid,
    build: Uuid,
    snapshot: Value,
    manifest: Value,
    files: Files,
    launch: Option<&'a LaunchBinding>,
    writable: bool,
    delegated: bool,
    _permit: tokio::sync::SemaphorePermit<'static>,
    effect: std::sync::atomic::AtomicBool,
}

impl<'a> Host<'a> {
    async fn open(
        service: &'a Service,
        id: Uuid,
        caller: Option<(&str, &'a LaunchBinding)>,
    ) -> Result<Self> {
        let actor = access::actor();
        if !enabled() || matches!(actor.as_str(), "" | "public") {
            return Err(denied());
        }
        let permit = LOADS
            .try_acquire()
            .map_err(|_| Status::resource_exhausted("Endpoint capacity reached"))?;
        let (build,snapshot,owner):(Uuid,Value,bool)=sqlx::query_as("SELECT b.id,d.body->'versions'->(b.version-1),b.actor=d.principal FROM documents d JOIN promotions p ON p.artifact_id=d.id JOIN builds b ON p.active=b.id WHERE d.kind='artifact' AND d.owner_id=$1 AND d.id=$2 AND b.status='succeeded' AND b.endpoint_abi=1 AND can_access(d.principal,d.acl,$3,'view')")
            .bind(OWNER).bind(id).bind(&actor).fetch_optional(&service.0.db).await.map_err(internal)?.ok_or_else(denied)?;
        if !declared(&snapshot) {
            return Err(denied());
        }
        let hashes = snapshot["files"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|f| {
                Some((
                    f["path"].as_str()?.to_owned(),
                    f["data"]["sha256"].as_str()?.to_owned(),
                ))
            })
            .collect();
        let (manifest, files) = load(&service.0.blobs, &hashes).await.map_err(internal)?;
        if caller.is_none() && (!owner || manifest["external"] != true) {
            return Err(denied());
        }
        let host = Self {
            _permit: permit,
            effect: Default::default(),
            service,
            actor,
            id,
            build,
            snapshot,
            manifest,
            files,
            launch: caller.map(|(_, key)| key),
            writable: false,
            delegated: caller.is_none_or(|(connection, _)| connection == "self"),
        };
        host.check(false).await?;
        Ok(host)
    }

    async fn check(&self, grant: bool) -> Result<()> {
        http::check_grant().await?;
        let db = &self.service.0.db;
        launch::Lease(db, self.launch).check().await?;
        if !sqlx::query_scalar::<_,bool>("SELECT EXISTS(SELECT FROM documents d JOIN promotions p ON p.artifact_id=d.id WHERE d.kind='artifact' AND d.owner_id=$1 AND d.id=$2 AND p.active=$3 AND can_access(d.principal,d.acl,$4,'view'))")
            .bind(OWNER).bind(self.id).bind(self.build).bind(&self.actor).fetch_one(db).await.map_err(internal)?{return Err(denied())}
        if let Some(key) = self.launch
            && self.delegated
            && !sqlx::query_scalar::<_, bool>("SELECT EXISTS(SELECT FROM launches WHERE id=$1 AND actor=$2 AND build_id=$3 AND expires_at>now())")
                .bind(Uuid::parse_str(&key.launch_id).map_err(|_|denied())?).bind(&self.actor).bind(self.build)
                .fetch_one(db).await.map_err(internal)?
        {
            return Err(denied());
        }
        if grant
            && (!self.delegated
                || !consent::approved(db, &self.actor, self.id, &self.snapshot).await)
        {
            return Err(denied());
        }
        Ok(())
    }

    fn binding(&self, alias: &str) -> Result<Binding> {
        launch::bindings(&self.snapshot)?
            .into_iter()
            .find(|b| b.alias == alias && !alias.starts_with("dep."))
            .ok_or_else(denied)
    }

    async fn call(&self, method: &str, args: Value) -> Result<Value> {
        self.check(true).await?;
        if !self.writable
            && !matches!(
                method,
                "store.get" | "store.find" | "store.listObjects" | "store.readObject"
            )
        {
            return Err(denied());
        }
        let alias = args[0].as_str().ok_or_else(denied)?;
        let input = &args[1];
        match method {
            "events.emit" if self.has_event(alias) => {
                catalog::validate_event(&self.manifest, alias, input)?;
                self.effect
                    .store(true, std::sync::atomic::Ordering::Relaxed);
                let id = events::emit(
                    &self.service.0.db,
                    self.build,
                    &self.actor,
                    alias,
                    if self.manifest["stores"]
                        .as_object()
                        .is_some_and(|s| !s.is_empty())
                    {
                        json!({})
                    } else {
                        input.clone()
                    },
                )
                .await?;
                Ok(json!({"id":id}))
            }
            "mcp.callTool"
                if std::env::var("ARTIFACTS_GUEST_REMOTE").as_deref() == Ok("1")
                    && contains(&self.manifest["mcp"], alias) =>
            {
                let b = self.binding(alias)?;
                if Uuid::parse_str(&b.connection_id).is_err() || b.constraints.is_empty() {
                    return Err(denied());
                }
                let params = json!({"name":input["name"],"arguments":input.get("arguments").cloned().unwrap_or(json!({}))});
                bridge::authorize(&b, "tools/call", &params)?;
                self.effect
                    .store(true, std::sync::atomic::Ordering::Relaxed);
                GUEST
                    .scope(
                        (),
                        crate::remote::call(
                            &self.service.1,
                            &b.connection_id,
                            "tools/call",
                            params,
                            launch::Lease(&self.service.0.db, self.launch),
                        ),
                    )
                    .await
            }
            _ if method.starts_with("store.") => self.store(alias, &method[6..], input).await,
            _ => Err(denied()),
        }
    }

    async fn store(&self, alias: &str, op: &str, input: &Value) -> Result<Value> {
        let spec = &self.manifest["stores"][alias];
        if !contains(&spec["operations"], op) {
            return Err(denied());
        }
        let binding = self.binding(spec["alias"].as_str().ok_or_else(denied)?)?;
        if binding.connection_id != "artifacts" || binding.resource_prefixes.is_empty() {
            return Err(denied());
        }
        let (name, params) = store_request(spec, op, input)?;
        bridge::authorize(
            &binding,
            "tools/call",
            &json!({"name":name,"arguments":params}),
        )?;
        let first_write =
            name == "write_batch" && !self.effect.swap(true, std::sync::atomic::Ordering::Relaxed);
        let result = GUEST
            .scope((), crate::stores::call(&self.service.0, name, params))
            .await
            .inspect_err(|e| {
                if first_write
                    && matches!(
                        e.code(),
                        tonic::Code::PermissionDenied
                            | tonic::Code::InvalidArgument
                            | tonic::Code::Aborted
                            | tonic::Code::NotFound
                    )
                {
                    self.effect
                        .store(false, std::sync::atomic::Ordering::Relaxed);
                }
            })?;
        match op {
            "listObjects" | "readObject" => Ok(result),
            "get" => record(&result["record"]),
            "delete" => Ok(json!({})),
            "find" => {
                let records = result["records"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(record)
                    .collect::<Result<Vec<_>>>()?;
                Ok(json!({"records":records,"nextCursor":result["nextCursor"]}))
            }
            _ => record(&result["written"][0]),
        }
    }

    fn has_event(&self, name: &str) -> bool {
        self.manifest["events"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|e| e["name"] == name)
    }

    async fn dispatch(mut self, method: &str, p: Value) -> Result<Value> {
        match catalog::resolve(&self.manifest, &self.files, method, &p)? {
            catalog::Action::Static(v) => Ok(v),
            catalog::Action::Run { handler, input } => {
                self.writable = method == "tools/call";
                let source = self.files.get(&handler).ok_or_else(denied)?;
                let db = &self.service.0.db;
                let invocation = INVOCATION
                    .try_with(|id| *id)
                    .unwrap_or_else(|_| Uuid::new_v4());
                if self.writable {
                    sqlx::query("INSERT INTO endpoint_invocations(id,actor,artifact_id,build_id,tool) VALUES($1,$2,$3,$4,$5)")
                        .bind(invocation).bind(&self.actor).bind(self.id).bind(self.build).bind(p["name"].as_str().ok_or_else(denied)?).execute(db).await.map_err(internal)?;
                }
                let result = async {
                    let output = runner::run(&self, source, input).await?;
                    self.check(
                        self.delegated
                            && (!self.manifest["stores"].is_null()
                                || self.effect.load(std::sync::atomic::Ordering::Relaxed)),
                    )
                    .await?;
                    if self.writable {
                        sqlx::query(
                            "UPDATE endpoint_invocations SET completed_at=now() WHERE id=$1",
                        )
                        .bind(invocation)
                        .execute(db)
                        .await
                        .map_err(internal)?;
                    }
                    Ok(output)
                }
                .await;
                let output = result.map_err(|err: Status| {
                    if self.effect.load(std::sync::atomic::Ordering::Relaxed) {
                        Status::aborted(format!(
                            "Unknown outcome: {invocation}. Check current state before retrying."
                        ))
                    } else {
                        err
                    }
                })?;
                match method {
                    "tools/call" => Ok(
                        json!({"content":[{"type":"text","text":output.to_string()}],"structuredContent":output}),
                    ),
                    "resources/read" => Ok(
                        json!({"contents":[{"uri":p["uri"],"mimeType":"application/json","text":output.to_string()}]}),
                    ),
                    "prompts/get" => serde_json::from_value::<rmcp::model::GetPromptResult>(output)
                        .map(|r| json!(r))
                        .map_err(|_| Status::invalid_argument("Invalid prompt result")),
                    _ => Err(denied()),
                }
            }
        }
    }

    async fn subscribe(&self, p: Value) -> Result<Messages> {
        if !self.delegated || !self.has_event(p["name"].as_str().ok_or_else(denied)?) {
            return Err(denied());
        }
        let db = self.service.0.db.clone();
        self.check(true).await?;
        let permit = Subscription::acquire(&self.actor, self.id)?;
        let stores = self.manifest["stores"]
            .as_object()
            .into_iter()
            .flat_map(|m| m.values())
            .map(|spec| {
                spec["id"]
                    .as_str()
                    .ok_or_else(denied)?
                    .parse::<Uuid>()
                    .map_err(|_| denied())
            })
            .collect::<Result<Vec<_>>>()?;
        if self.manifest["mcp"]
            .as_array()
            .is_some_and(|a| !a.is_empty())
        {
            return Err(denied());
        }
        let (id, build, actor) = (self.id, self.build, self.actor.clone());
        let mut stream = events::stream(db.clone(), build, actor.clone(), p).await?;
        Ok(Box::pin(async_stream::try_stream! {
            let _permit=permit;
            while let Some(item)=stream.next().await{
                // Arbitrary event payloads cannot be filtered by current per-record policies.
                if !stores.is_empty() && !sqlx::query_scalar::<_,bool>("SELECT NOT EXISTS(SELECT FROM unnest($1::uuid[]) AS s(id) WHERE NOT EXISTS (SELECT FROM documents d WHERE d.owner_id=$2 AND d.kind='store' AND d.id=s.id AND can_access(d.principal,d.acl,$3,'admin')))")
                    .bind(&stores).bind(OWNER).bind(&actor).fetch_one(&db).await.map_err(internal)? {Err(denied())?}
                {
                    let snapshot=sqlx::query_scalar::<_,Value>("SELECT d.body->'versions'->(b.version-1) FROM documents d JOIN promotions p ON p.artifact_id=d.id JOIN builds b ON b.id=p.active WHERE d.kind='artifact' AND d.owner_id=$1 AND d.id=$2 AND p.active=$3 AND can_access(d.principal,d.acl,$4,'view')")
                        .bind(OWNER).bind(id).bind(build).bind(&actor).fetch_optional(&db).await.map_err(internal)?.ok_or_else(denied)?;
                    if !consent::approved(&db,&actor,id,&snapshot).await {Err(denied())?}
                }
                yield item?;
            }
        }))
    }
}

fn contains(array: &Value, item: &str) -> bool {
    array
        .as_array()
        .is_some_and(|v| v.iter().any(|s| s == item))
}
fn record(r: &Value) -> Result<Value> {
    let fields: Value =
        serde_json::from_str(r["fieldsJson"].as_str().ok_or_else(denied)?).map_err(internal)?;
    Ok(json!({"id":r["key"]["id"],"revision":r["revision"],"fields":fields}))
}

fn store_request(spec: &Value, op: &str, input: &Value) -> Result<(&'static str, Value)> {
    let collection = &spec["collection"];
    let id = &spec["id"];
    let prefix = spec["prefix"].as_str().unwrap_or_default();
    let key = json!({"collection":collection,"id":if op=="get"{input}else{&input["id"]}});
    match op {
        "listObjects" => Ok((
            "list_objects",
            json!({"storeId":id,"prefix":prefix,"limit":50,"cursor":input["cursor"].as_str().unwrap_or_default()}),
        )),
        "readObject" => {
            let path = input["key"]
                .as_str()
                .filter(|key| key.starts_with(prefix))
                .ok_or_else(denied)?;
            let mut args = json!({"key":{"storeId":id,"key":path}});
            if let Some(revision) = input.get("revision") {
                args["revision"] = revision.clone()
            }
            Ok(("read_object", args))
        }
        "get" => Ok(("get_record", json!({"storeId":id,"key":key}))),
        "find" => Ok((
            "find_records",
            json!({"storeId":id,"collection":collection,"cursor":input["cursor"].as_str().unwrap_or_default(),"limit":input["limit"].as_u64().unwrap_or(50).clamp(1,100),"filters":input.get("filters").cloned().unwrap_or(json!([]))}),
        )),
        "create" | "update" | "delete" => {
            let mut body = json!({"key":key});
            if op != "create" {
                body["expectedRevision"] = json!(
                    input["revision"]
                        .as_str()
                        .filter(|v| !v.is_empty())
                        .ok_or_else(denied)?
                )
            }
            if op != "delete" {
                if !input["fields"].is_object() {
                    return Err(denied());
                }
                body["fieldsJson"] = json!(input["fields"].to_string());
            }
            let mutation = if op == "delete" {
                json!({"delete":body})
            } else {
                json!({"put":body})
            };
            Ok(("write_batch", json!({"storeId":id,"mutations":[mutation]})))
        }
        _ => Err(denied()),
    }
}

pub async fn internal_call(
    service: &Service,
    connection: &str,
    key: &LaunchBinding,
    method: &str,
    p: Value,
) -> Result<Value> {
    let id = target(service, connection, key).await?;
    Host::open(service, id, Some((connection, key)))
        .await?
        .dispatch(method, p)
        .await
}
pub async fn internal_events(
    service: &Service,
    connection: &str,
    key: &LaunchBinding,
    p: Value,
) -> Result<Messages> {
    let id = target(service, connection, key).await?;
    Host::open(service, id, Some((connection, key)))
        .await?
        .subscribe(p)
        .await
}
async fn external_call(service: &Service, id: Uuid, method: &str, p: Value) -> Result<Value> {
    Host::open(service, id, None)
        .await?
        .dispatch(method, p)
        .await
}
async fn external_events(service: &Service, id: Uuid, p: Value) -> Result<Messages> {
    Host::open(service, id, None).await?.subscribe(p).await
}

#[test]
fn broker_enforces_collection_and_revision() {
    let spec = json!({"id":"store","collection":"tasks"});
    let mut input = json!({"collection":"other","id":"a","fields":{"title":"abc"}});
    assert!(store_request(&spec, "update", &input).is_err());
    input["revision"] = json!("4");
    let (_, p) = store_request(&spec, "update", &input).unwrap();
    assert_eq!(p["mutations"][0]["put"]["key"]["collection"], "tasks");
    assert_eq!(p["mutations"][0]["put"]["expectedRevision"], "4");
    assert!(store_request(&spec, "drop", &input).is_err());
    let objects = json!({"id":"store","collection":"objects","prefix":"docs/"});
    assert!(store_request(&objects, "readObject", &json!({"key":"other/file"})).is_err());
    assert_eq!(
        store_request(&objects, "listObjects", &json!({"prefix":""}))
            .unwrap()
            .1["prefix"],
        "docs/"
    );
}
