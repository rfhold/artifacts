use crate::{
    OWNER, Storage, internal,
    rpc::{storage_service_server::StorageService, store_service_server::StoreService, *},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tonic::{Request, Response, Status};
use uuid::Uuid;

mod guest;
mod policy;
mod records;
use crate::access::{actor, store_io};
use policy::{Policy, denied, require};
mod schema;
#[cfg(test)]
mod tests;
mod tools;
pub use policy::event_allowed;
pub use tools::{call, tools};

pub struct Service(pub Storage);
type Result<T> = std::result::Result<T, Status>;

fn invalid(reason: impl std::fmt::Display) -> Status {
    Status::invalid_argument(reason.to_string())
}

fn required<T>(field: Option<T>) -> Result<T> {
    field.ok_or_else(|| invalid("Missing required field"))
}

fn check_revision(actual: Option<&str>, expected: Option<&str>) -> Result<()> {
    match (actual, expected) {
        (Some(_), None) => Err(Status::already_exists("Item already exists")),
        (None, Some(_)) => Err(Status::not_found("Item not found")),
        _ if actual != expected => Err(Status::aborted("Revision changed. Reload before saving.")),
        _ => Ok(()),
    }
}

fn validate_object_path(path: &str) -> Result<()> {
    if path.split('/').any(|s| matches!(s.trim(), "" | "." | "..")) {
        return Err(invalid("Invalid object path"));
    }
    Ok(())
}

fn page<T>(
    mut rows: Vec<T>,
    cursor: &str,
    limit: u32,
    key: impl Fn(&T) -> &str,
) -> Result<(Vec<T>, String)> {
    if !cursor.is_empty() {
        let last = URL_SAFE_NO_PAD.decode(cursor).map_err(invalid)?;
        let index = rows
            .iter()
            .position(|r| key(r).as_bytes() == last)
            .ok_or_else(|| invalid("Invalid or stale cursor"))?;
        rows.drain(..=index);
    }
    let limit = if limit == 0 { 100 } else { limit.min(1000) } as usize;
    let next = if rows.len() > limit {
        rows.truncate(limit);
        let last = key(&rows[limit - 1]);
        if guest::active() && last.len() > guest::IPC / 4 * 3 {
            return Err(guest::oversized());
        }
        URL_SAFE_NO_PAD.encode(last)
    } else {
        String::new()
    };
    Ok((rows, next))
}

#[derive(Deserialize, Serialize)]
struct Item {
    path: String,
    data: Value,
    #[serde(default)]
    revision: String,
    #[serde(flatten)]
    extra: serde_json::Map<String, Value>,
}

impl Item {
    fn touch(&mut self) {
        self.extra.insert(
            "updatedAt".into(),
            json!(prost_types::Timestamp::from(std::time::SystemTime::now()).to_string()),
        );
    }

    fn new(path: String, data: Value) -> Self {
        Self {
            path,
            data,
            revision: Uuid::new_v4().to_string(),
            extra: Default::default(),
        }
    }
}

#[derive(Default, Deserialize, Serialize)]
struct Body {
    #[serde(skip)]
    policy: Policy,
    name: String,
    kind: String,
    items: Vec<Item>,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    schema: Value,
    #[serde(flatten)]
    extra: serde_json::Map<String, Value>,
}

struct Snapshot {
    id: String,
    revision: u32,
    body: Body,
}

impl Snapshot {
    fn decode((id, revision, body): (String, i32, Value)) -> Result<Self> {
        let mut body: Body = serde_json::from_value(body).map_err(invalid)?;
        // The web editor replaces edited items without per-item metadata.
        for item in &mut body.items {
            if item.revision.is_empty() {
                item.revision = revision.to_string();
            }
        }
        Ok(Self {
            id,
            revision: revision as u32,
            body,
        })
    }

    fn store(&self) -> Result<Store> {
        let kind = match self.body.kind.as_str() {
            "objects" => store_spec::Kind::Objects(ObjectStore {}),
            _ => store_spec::Kind::Relational(self.body.relational()?),
        };
        Ok(Store {
            id: self.id.clone(),
            revision: self.revision.to_string(),
            spec: Some(StoreSpec {
                name: self.body.name.clone(),
                kind: Some(kind),
            }),
        })
    }

    async fn save(&mut self, storage: &Storage, remove: bool) -> Result<()> {
        let json = if remove {
            None
        } else {
            let json = serde_json::to_string(&self.body).map_err(internal)?;
            if guest::active() {
                // Check the same JSONB representation as load before committing a write.
                if json.len() > guest::SNAPSHOT as usize
                    || sqlx::query_scalar::<_, i32>("SELECT octet_length($1::text::jsonb::text)")
                        .bind(&json)
                        .fetch_one(&storage.db)
                        .await
                        .map_err(internal)?
                        > guest::SNAPSHOT
                {
                    return Err(guest::oversized());
                }
            }
            Some(json)
        };
        self.revision = store_io(storage.write_document(Request::new(WriteDocumentRequest {
            id: self.id.clone(),
            kind: DocumentKind::Store as i32,
            expected_revision: self.revision,
            json,
        })))
        .await?
        .into_inner()
        .revision;
        Ok(())
    }
}

impl Body {
    fn set_spec(&mut self, spec: StoreSpec) -> Result<()> {
        if spec.name.trim().is_empty() {
            return Err(invalid("Expected a store name"));
        }
        let (kind, schema) = match required(spec.kind)? {
            store_spec::Kind::Objects(_) => ("objects", Value::Null),
            store_spec::Kind::Relational(schema) => {
                schema::validate(&schema, &self.items)?;
                ("relational", schema::encode(schema)?)
            }
        };
        if !self.kind.is_empty() && self.kind != kind {
            return Err(Status::failed_precondition("Cannot change store kind"));
        }
        self.kind = kind.into();
        self.name = spec.name;
        self.schema = schema;
        Ok(())
    }

    fn relational(&self) -> Result<RelationalStore> {
        if self.kind != "relational" {
            return Err(Status::failed_precondition("Expected a relational store"));
        }
        schema::decode(&self.schema, &self.items)
    }

    fn item(&self, path: &str) -> Result<&Item> {
        self.items
            .iter()
            .find(|i| i.path == path)
            .ok_or_else(|| Status::not_found("Item not found"))
    }

    fn check(&self, path: &str, expected: Option<&str>) -> Result<Option<usize>> {
        let index = self.items.iter().position(|i| i.path == path);
        check_revision(index.map(|i| self.items[i].revision.as_str()), expected)?;
        Ok(index)
    }

    fn replace(&mut self, index: Option<usize>, item: Item) {
        match index {
            Some(i) => self.items[i] = item,
            None => self.items.push(item),
        }
    }

    fn move_object(
        &mut self,
        path: &str,
        destination: String,
        expected: &str,
    ) -> Result<&mut Item> {
        validate_object_path(&destination)?;
        let index = required(self.check(path, Some(expected))?)?;
        self.check(&destination, None)?;
        let item = &mut self.items[index];
        item.path = destination;
        item.revision = Uuid::new_v4().to_string();
        item.touch();
        Ok(item)
    }

    fn delete(&mut self, path: &str, expected: &str) -> Result<()> {
        let index = required(self.check(path, Some(expected))?)?;
        self.items.remove(index);
        Ok(())
    }
}

impl Service {
    async fn load(&self, id: &str) -> Result<Snapshot> {
        let actor = actor();
        let (revision, body, principal, acl, admin) =
            sqlx::query_as::<_, (i32, Option<Value>, String, Option<Value>, bool)>(
                "SELECT revision,
                    CASE WHEN $4::int IS NULL THEN body WHEN octet_length(body::text) <= $4 THEN body END,
                    principal,
                    CASE WHEN $4::int IS NULL THEN acl WHEN octet_length(acl::text) <= $4 THEN acl END,
                    can_access(principal,acl,$3,'admin')
                 FROM documents WHERE owner_id=$1 AND kind='store' AND id=$2",
            )
            .bind(OWNER)
            .bind(Uuid::parse_str(id).map_err(invalid)?)
            .bind(&actor)
            .bind(guest::active().then_some(guest::SNAPSHOT))
            .fetch_optional(&self.0.db)
            .await
            .map_err(internal)?
            .ok_or_else(denied)?;
        let acl = acl.ok_or_else(denied)?;
        let mut policy = Policy::new(&actor, Some(&principal), &acl, admin)?;
        let body = body.ok_or_else(guest::oversized)?;
        policy.load_audience(&self.0.db).await?;
        let mut doc = Snapshot::decode((id.to_string(), revision, body))?;
        doc.body.policy = policy;
        Ok(doc)
    }

    async fn objects(&self, id: &str) -> Result<Snapshot> {
        let doc = self.load(id).await?;
        if doc.body.kind != "objects" {
            return Err(Status::failed_precondition("Expected an object store"));
        }
        Ok(doc)
    }

    async fn info(&self, id: &str, item: &Item) -> Result<ObjectInfo> {
        let content_type = item.data["type"].as_str().unwrap_or_default();
        if guest::active()
            && item.path.len() + content_type.len() + item.revision.len() > guest::IPC
        {
            return Err(guest::oversized());
        }
        let (size, updated_at) = match (
            item.extra.get("size").and_then(Value::as_u64),
            item.extra.get("updatedAt").and_then(Value::as_str),
        ) {
            (Some(size), Some(updated)) => (
                size,
                updated
                    .parse::<prost_types::Timestamp>()
                    .map_err(internal)?,
            ),
            (_, updated) => {
                let hash = required(item.data["sha256"].as_str())?;
                if !crate::valid_hash(hash) {
                    return Err(invalid("Invalid blob hash"));
                }
                let meta = self
                    .0
                    .blobs
                    .head(&format!("{OWNER}/{hash}").into())
                    .await
                    .map_err(internal)?;
                (
                    meta.size,
                    updated
                        .map(str::parse)
                        .transpose()
                        .map_err(internal)?
                        .unwrap_or(prost_types::Timestamp {
                            seconds: meta.last_modified.timestamp(),
                            nanos: meta.last_modified.timestamp_subsec_nanos() as i32,
                        }),
                )
            }
        };
        Ok(ObjectInfo {
            key: Some(ObjectKey {
                store_id: id.into(),
                key: item.path.clone(),
            }),
            content_type: content_type.into(),
            size,
            revision: item.revision.clone(),
            updated_at: Some(updated_at),
        })
    }
}

#[tonic::async_trait]
impl StoreService for Service {
    async fn list_stores(
        &self,
        req: Request<ListStoresRequest>,
    ) -> Result<Response<ListStoresResponse>> {
        let req = req.into_inner();
        require(!matches!(actor().as_str(), "" | "public"))?;
        let rows=sqlx::query_as::<_,(String,i32,Value)>("SELECT id::text, revision, body FROM documents WHERE owner_id=$1 AND kind='store' AND can_access(principal,acl,$2,'admin') ORDER BY id")
            .bind(OWNER).bind(actor()).fetch_all(&self.0.db).await.map_err(internal)?;
        let (rows, next_cursor) = page(rows, &req.cursor, req.limit, |row| &row.0)?;
        let stores = rows
            .into_iter()
            .map(|row| Snapshot::decode(row)?.store())
            .collect::<Result<_>>()?;
        Ok(Response::new(ListStoresResponse {
            stores,
            next_cursor,
        }))
    }

    async fn get_store(&self, req: Request<GetStoreRequest>) -> Result<Response<GetStoreResponse>> {
        let doc = self.load(&req.into_inner().id).await?;
        require(doc.body.policy.admin)?;
        Ok(Response::new(GetStoreResponse {
            store: Some(doc.store()?),
        }))
    }

    async fn create_store(
        &self,
        req: Request<CreateStoreRequest>,
    ) -> Result<Response<CreateStoreResponse>> {
        require(!matches!(actor().as_str(), "" | "public"))?;
        let mut doc = Snapshot {
            id: Uuid::new_v4().to_string(),
            revision: 0,
            body: Body::default(),
        };
        doc.body.set_spec(required(req.into_inner().spec)?)?;
        doc.save(&self.0, false).await?;
        Ok(Response::new(CreateStoreResponse {
            store: Some(doc.store()?),
        }))
    }

    async fn update_store(
        &self,
        req: Request<UpdateStoreRequest>,
    ) -> Result<Response<UpdateStoreResponse>> {
        let req = req.into_inner();
        let mut doc = self.load(&req.id).await?;
        require(
            doc.body.policy.admin && doc.body.items.iter().all(|i| doc.body.allows(i, "read")),
        )?;
        check_revision(
            Some(&doc.revision.to_string()),
            Some(&req.expected_revision),
        )?;
        doc.body.set_spec(required(req.spec)?)?;
        doc.save(&self.0, false).await?;
        Ok(Response::new(UpdateStoreResponse {
            store: Some(doc.store()?),
        }))
    }

    async fn delete_store(
        &self,
        req: Request<DeleteStoreRequest>,
    ) -> Result<Response<DeleteStoreResponse>> {
        let req = req.into_inner();
        let mut doc = self.load(&req.id).await?;
        require(doc.body.policy.owner)?;
        check_revision(
            Some(&doc.revision.to_string()),
            Some(&req.expected_revision),
        )?;
        doc.save(&self.0, true).await?;
        Ok(Response::new(DeleteStoreResponse {}))
    }

    async fn get_record(
        &self,
        req: Request<GetRecordRequest>,
    ) -> Result<Response<GetRecordResponse>> {
        let req = req.into_inner();
        let body = self.load(&req.store_id).await?.body;
        let path = records::path(&body.relational()?, required(req.key)?)?;
        let item = body.readable(&path)?;
        if guest::active() {
            guest::Budget::reply().record(item)?;
        }
        Ok(Response::new(GetRecordResponse {
            record: Some(item.record()?),
        }))
    }

    async fn find_records(
        &self,
        req: Request<FindRecordsRequest>,
    ) -> Result<Response<FindRecordsResponse>> {
        let req = req.into_inner();
        let body = self.load(&req.store_id).await?.body;
        Ok(Response::new(body.find(req)?))
    }

    async fn list_related_records(
        &self,
        req: Request<ListRelatedRecordsRequest>,
    ) -> Result<Response<ListRelatedRecordsResponse>> {
        let req = req.into_inner();
        let body = self.load(&req.store_id).await?.body;
        Ok(Response::new(body.related(req)?))
    }

    async fn write_batch(
        &self,
        req: Request<WriteBatchRequest>,
    ) -> Result<Response<WriteBatchResponse>> {
        let req = req.into_inner();
        let mut doc = self.load(&req.store_id).await?;
        let written = doc.body.apply(req.mutations)?;
        doc.save(&self.0, false).await?;
        Ok(Response::new(WriteBatchResponse { written }))
    }

    async fn list_objects(
        &self,
        req: Request<ListObjectsRequest>,
    ) -> Result<Response<ListObjectsResponse>> {
        let req = req.into_inner();
        let doc = self.objects(&req.store_id).await?;
        require(doc.body.policy.can_list(true, &req.prefix))?;
        let mut items: Vec<_> = doc
            .body
            .items
            .iter()
            .filter(|i| i.path.starts_with(&req.prefix) && doc.body.allows(i, "read"))
            .collect();
        items.sort_by_key(|i| &i.path);
        let (items, next_cursor) = page(items, &req.cursor, req.limit, |i| &i.path)?;
        let mut budget = guest::active().then(guest::Budget::reply);
        if let Some(budget) = &mut budget {
            budget.page(items.len(), &next_cursor)?;
        }
        let mut objects = Vec::new();
        for item in items {
            let info = self.info(&doc.id, item).await?;
            if let Some(budget) = &mut budget {
                budget.object(&info)?;
            }
            objects.push(info)
        }
        Ok(Response::new(ListObjectsResponse {
            objects,
            next_cursor,
        }))
    }

    async fn read_object(
        &self,
        req: Request<ReadObjectRequest>,
    ) -> Result<Response<ReadObjectResponse>> {
        let req = req.into_inner();
        let key = required(req.key)?;
        let doc = self.objects(&key.store_id).await?;
        let item = doc.body.readable(&key.key)?;
        if let Some(revision) = req.revision {
            check_revision(Some(&item.revision), Some(&revision))?
        }
        let object = self.info(&doc.id, item).await?;
        let hash = required(item.data["sha256"].as_str())?;
        let data = if guest::active() {
            guest::blob(&self.0, hash, &object).await?
        } else {
            store_io(self.0.get_blob(Request::new(GetBlobRequest {
                sha256: hash.into(),
            })))
            .await?
            .into_inner()
            .data
        };
        Ok(Response::new(ReadObjectResponse {
            object: Some(object),
            data,
        }))
    }

    async fn put_object(
        &self,
        req: Request<PutObjectRequest>,
    ) -> Result<Response<PutObjectResponse>> {
        let req = req.into_inner();
        let key = required(req.key)?;
        validate_object_path(&key.key)?;
        let mut doc = self.objects(&key.store_id).await?;
        let guard = if req.expected_revision.is_some() {
            let prior = doc.body.item(&key.key).map_err(|_| denied())?;
            require(doc.body.allows(prior, "update"))?;
            prior.guard().clone()
        } else {
            let guard = doc.body.policy.creator();
            require(
                doc.body
                    .policy
                    .permits(true, &key.key, "create", &guard, &[]),
            )?;
            guard
        };
        let index = doc.body.check(&key.key, req.expected_revision.as_deref())?;
        let size = req.data.len();
        let hash = store_io(
            self.0
                .put_blob(Request::new(PutBlobRequest { data: req.data })),
        )
        .await?
        .into_inner()
        .sha256;
        let mut item = Item::new(key.key, json!({"sha256":hash,"type":req.content_type}));
        item.extra.insert("guard".into(), guard);
        item.extra.insert("size".into(), json!(size));
        item.touch();
        let object = self.info(&doc.id, &item).await?;
        doc.body.replace(index, item);
        doc.save(&self.0, false).await?;
        Ok(Response::new(PutObjectResponse {
            object: Some(object),
        }))
    }

    async fn move_object(
        &self,
        req: Request<MoveObjectRequest>,
    ) -> Result<Response<MoveObjectResponse>> {
        let req = req.into_inner();
        let key = required(req.key)?;
        let mut doc = self.objects(&key.store_id).await?;
        let source = doc.body.readable(&key.key)?;
        require(
            doc.body.allows(source, "move")
                && ["move", "create"].iter().all(|op| {
                    doc.body
                        .policy
                        .permits(true, &req.destination, op, source.guard(), &[])
                }),
        )?;
        let item = doc
            .body
            .move_object(&key.key, req.destination, &req.expected_revision)?;
        let object = self.info(&doc.id, item).await?;
        doc.save(&self.0, false).await?;
        Ok(Response::new(MoveObjectResponse {
            object: Some(object),
        }))
    }

    async fn delete_object(
        &self,
        req: Request<DeleteObjectRequest>,
    ) -> Result<Response<DeleteObjectResponse>> {
        let req = req.into_inner();
        let key = required(req.key)?;
        let mut doc = self.objects(&key.store_id).await?;
        require(
            doc.body
                .item(&key.key)
                .is_ok_and(|item| doc.body.allows(item, "delete")),
        )?;
        doc.body.delete(&key.key, &req.expected_revision)?;
        doc.save(&self.0, false).await?;
        Ok(Response::new(DeleteObjectResponse {}))
    }
}
