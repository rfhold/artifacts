use super::*;

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct BuildRequest {
    artifact_id: String,
    version: i32,
    #[serde(default)]
    force: bool,
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct BuildList {
    artifact_id: String,
    #[serde(default)]
    cursor: String,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct Logs {
    id: String,
    #[serde(default)]
    after: i64,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct NewOrigin {
    origin: String,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct EditOrigin {
    id: String,
    origin: String,
}

fn build(b: &Build) -> Value {
    json!({"id":b.id,"artifactId":b.artifact_id,"version":b.version,"shellId":b.shell_id,
        "digest":b.digest,"status":b.status,"attempt":b.attempt,"cached":b.cached,"createdAt":b.created_at,
        "startedAt":b.started_at,"finishedAt":b.finished_at,"error":b.error})
}

pub(super) async fn request_build(storage: &Storage, input: BuildRequest) -> Output {
    let row = builds::Service(storage.db.clone())
        .request_build(Request::new(RequestBuildRequest {
            artifact_id: input.artifact_id,
            version: input.version,
            force: input.force,
        }))
        .await?
        .into_inner()
        .build
        .ok_or_else(|| Status::internal("Missing build"))?;
    Ok(build(&row))
}

pub(super) async fn get_build(storage: &Storage, input: Id) -> Output {
    let b = builds::Service(storage.db.clone())
        .get_build(Request::new(GetBuildRequest { id: input.id }))
        .await?
        .into_inner()
        .build
        .ok_or_else(|| Status::internal("Missing build"))?;
    Ok(
        json!({"id":b.id,"status":b.status,"error":b.error,"cached":b.cached,"artifact_id":b.artifact_id,"version":b.version}),
    )
}

pub(super) async fn list_builds(storage: &Storage, input: BuildList) -> Output {
    let list = builds::Service(storage.db.clone())
        .list_builds(Request::new(ListBuildsRequest {
            artifact_id: input.artifact_id,
            cursor: input.cursor,
        }))
        .await?
        .into_inner();
    Ok(
        json!({"builds":list.builds.iter().map(build).collect::<Vec<_>>(),
        "activeId":list.active_id,"pendingId":list.pending_id,"nextCursor":list.next_cursor}),
    )
}

pub(super) async fn get_build_logs(storage: &Storage, input: Logs) -> Output {
    let list = builds::Service(storage.db.clone())
        .get_build_logs(Request::new(GetBuildLogsRequest {
            id: input.id,
            after: input.after,
        }))
        .await?
        .into_inner();
    let logs=list.logs.iter().map(|log|json!({
        "seq":log.seq,"attempt":log.attempt,"stream":log.stream,"content":log.content,"createdAt":log.created_at
    })).collect::<Vec<_>>();
    Ok(json!({"logs":logs,"more":list.more}))
}

pub(super) async fn cancel_build(storage: &Storage, input: Id) -> Output {
    builds::Service(storage.db.clone())
        .cancel_build(Request::new(CancelBuildRequest { id: input.id }))
        .await?;
    Ok(json!({}))
}

pub(super) async fn list_origins(storage: &Storage, _: Empty) -> Output {
    let list = builds::Service(storage.db.clone())
        .list_origins(Request::new(ListOriginsRequest {}))
        .await?
        .into_inner();
    Ok(json!(
        list.origins
            .iter()
            .map(|o| json!({"id":o.id,"origin":o.origin,"artifact_id":o.artifact_id}))
            .collect::<Vec<_>>()
    ))
}

async fn save(storage: &Storage, id: String, origin: String) -> Output {
    let row = builds::Service(storage.db.clone())
        .save_origin(Request::new(SaveOriginRequest { id, origin }))
        .await?
        .into_inner()
        .origin
        .ok_or_else(|| Status::internal("No origin returned"))?;
    Ok(json!({"id":row.id,"origin":row.origin}))
}

pub(super) async fn create_origin(storage: &Storage, input: NewOrigin) -> Output {
    save(storage, String::new(), input.origin).await
}

pub(super) async fn update_origin(storage: &Storage, input: EditOrigin) -> Output {
    if input.id.is_empty() {
        return Err(Status::invalid_argument("Origin ID required"));
    }
    save(storage, input.id, input.origin).await
}

pub(super) async fn delete_origin(storage: &Storage, input: Id) -> Output {
    builds::Service(storage.db.clone())
        .delete_origin(Request::new(DeleteOriginRequest { id: input.id }))
        .await?;
    Ok(json!({}))
}
