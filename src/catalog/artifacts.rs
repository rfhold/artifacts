use super::*;
use crate::dependencies::{Pin, Requirements};
use std::collections::BTreeMap;

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Grant {
    alias: String,
    connection_id: String,
    /// Numeric BridgeOperation values; an empty list grants nothing.
    operations: Vec<i32>,
    #[serde(default)]
    tools: Vec<String>,
    #[serde(default)]
    resource_prefixes: Vec<String>,
    /// JSON strings containing exact tool/event argument constraints.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    constraints: Vec<String>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct Create {
    /// Purposes by binding alias (including dep.<import>.<slot>) and publicAccess alias list.
    access: Option<Value>,
    imports: Option<BTreeMap<String, Pin>>,
    exports: Option<BTreeMap<String, String>>,
    requirements: Option<Requirements>,
    title: String,
    /// Choose a shell from list_shells: solid-v0, svelte-v0 or mcp-v1 (headless).
    shell_id: String,
    /// UTF-8 source files keyed by relative path. Omit for the shell starter.
    files: Option<BTreeMap<String, String>>,
    /// Defaults to the shell's defaultEntry, artifact.json for mcp-v1.
    entry: Option<String>,
    /// Existing unassigned runtime origin ID.
    origin_id: Option<String>,
    bindings: Option<Vec<Grant>>,
    /// Public JSON settings bundled with this version, exposed via shell:config.
    config: Option<BTreeMap<String, Value>>,
    appearance: Option<crate::appearance::Settings>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Update {
    /// Replace purposes and publicAccess.
    access: Option<Value>,
    imports: Option<BTreeMap<String, Pin>>,
    exports: Option<BTreeMap<String, String>>,
    requirements: Option<Requirements>,
    id: String,
    expected_revision: u32,
    title: Option<String>,
    shell_id: Option<String>,
    entry: Option<String>,
    /// Add or replace UTF-8 files by path. A null value deletes the path.
    files: Option<BTreeMap<String, Option<String>>>,
    /// Set to an empty string to unassign the runtime origin.
    origin_id: Option<String>,
    /// Replace the entire binding list. Use [] to remove all access.
    bindings: Option<Vec<Grant>>,
    /// Replace public shell:config settings. Omit to keep them, or pass {} to clear.
    config: Option<BTreeMap<String, Value>>,
    /// Replace appearance. Omit to keep it or pass {} to reset.
    appearance: Option<crate::appearance::Settings>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct Promote {
    id: String,
    version: i32,
    expected_revision: u32,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct Version {
    pub(super) id: String,
    pub(super) version: usize,
}

async fn shells(storage: &Storage) -> Result<Vec<Shell>, Status> {
    Ok(shells::Catalog(storage.db.clone())
        .list_shells(Request::new(ListShellsRequest {}))
        .await?
        .into_inner()
        .shells)
}

pub(super) async fn list_shells(storage: &Storage, _: Empty) -> Output {
    let shells = shells(storage).await?.into_iter().map(|s|json!({
        "id":s.id,"displayName":s.display_name,"entryExtensions":s.entry_extensions,
        "bridgeVersion":s.bridge_version,"starterSource":s.starter_source,"defaultEntry":s.default_entry
    })).collect::<Vec<_>>();
    Ok(json!({"shells":shells}))
}

fn versions(body: &Value) -> Result<&Vec<Value>, Status> {
    body["versions"]
        .as_array()
        .filter(|v| !v.is_empty())
        .ok_or_else(|| Status::internal("No saved versions"))
}

fn summary(id: &str, revision: u32, body: &Value) -> Output {
    let versions = versions(body)?;
    let last = &versions[versions.len() - 1];
    Ok(
        json!({"id":id,"title":last["title"],"shellId":last["shellId"],"revision":revision,
        "originId":body["originId"],"promoted":body["promoted"],"latestVersion":versions.len()}),
    )
}

pub(super) async fn list_artifacts(storage: &Storage, _: Empty) -> Output {
    let rows = documents(storage, DocumentKind::Artifact)
        .await?
        .into_iter()
        .map(|(id, revision, body)| summary(&id, revision, &body))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(json!({"artifacts":rows}))
}

pub(super) async fn get_artifact(storage: &Storage, input: Id) -> Output {
    let (revision, body) = document(storage, DocumentKind::Artifact, &input.id).await?;
    Ok(json!({"artifact":summary(&input.id,revision,&body)?,"version":versions(&body)?.last()}))
}

pub(super) async fn list_artifact_versions(storage: &Storage, input: Id) -> Output {
    let (_, body) = document(storage, DocumentKind::Artifact, &input.id).await?;
    let rows = versions(&body)?
        .iter()
        .enumerate()
        .map(|(i, v)| {
            json!({
                "version":i+1,"title":v["title"],"shellId":v["shellId"],"saved":v["saved"]
            })
        })
        .collect::<Vec<_>>();
    Ok(json!({"versions":rows}))
}

pub(super) async fn get_artifact_version(storage: &Storage, input: Version) -> Output {
    let (_, body) = document(storage, DocumentKind::Artifact, &input.id).await?;
    let v = input
        .version
        .checked_sub(1)
        .and_then(|index| body["versions"].get(index))
        .ok_or_else(|| Status::not_found("Version not found"))?;
    Ok(json!({"id":input.id,"number":input.version,"version":v}))
}

pub(super) async fn create_artifact(storage: &Storage, input: Create) -> Output {
    let shell = shells(storage)
        .await?
        .into_iter()
        .find(|s| s.id == input.shell_id)
        .ok_or_else(|| Status::invalid_argument("Unknown shell"))?;
    let entry = input.entry.unwrap_or(shell.default_entry);
    let files = input
        .files
        .unwrap_or_else(|| [(entry.clone(), shell.starter_source)].into());
    let patch = Update {
        access: input.access,
        imports: input.imports,
        exports: input.exports,
        requirements: input.requirements,
        id: uuid::Uuid::new_v4().to_string(),
        expected_revision: 0,
        title: Some(input.title),
        shell_id: Some(shell.id),
        entry: Some(entry),
        origin_id: input.origin_id,
        bindings: input.bindings,
        config: input.config,
        appearance: input.appearance,
        files: Some(
            files
                .into_iter()
                .map(|(path, source)| (path, Some(source)))
                .collect(),
        ),
    };
    append(storage, patch, json!({"versions":[]})).await
}

pub(super) async fn update_artifact(storage: &Storage, input: Update) -> Output {
    let (revision, body) = document(storage, DocumentKind::Artifact, &input.id).await?;
    if revision != input.expected_revision {
        return Err(Status::aborted("Changed elsewhere. Reload before saving."));
    }
    append(storage, input, body).await
}

async fn append(storage: &Storage, input: Update, mut body: Value) -> Output {
    let versions = body["versions"]
        .as_array_mut()
        .ok_or_else(|| Status::internal("Missing versions"))?;
    let mut next = versions
        .last()
        .cloned()
        .unwrap_or_else(|| json!({"files":[]}));
    if let Some(title) = input.title {
        if title.trim().is_empty() {
            return Err(Status::invalid_argument("Title required"));
        }
        next["title"] = title.into();
    }
    if let Some(shell) = input.shell_id {
        next["shellId"] = shell.into()
    }
    if let Some(entry) = input.entry {
        next["entry"] = entry.into()
    }
    if let Some(access) = input.access {
        next["access"] = access;
    }
    if let Some(bindings) = input.bindings {
        next["bindings"] = json!(bindings)
    }
    if let Some(imports) = input.imports {
        next["imports"] = json!(imports);
    }
    if let Some(exports) = input.exports {
        next["exports"] = json!(exports);
    }
    if let Some(requirements) = input.requirements {
        next["requirements"] = json!(requirements);
    }
    if let Some(config) = input.config {
        next["config"] = json!(config)
    }
    if let Some(appearance) = input.appearance {
        next["appearance"] = json!(appearance)
    }
    let entry = next["entry"].clone();
    let files = next["files"]
        .as_array_mut()
        .ok_or_else(|| Status::internal("Missing files"))?;
    for (path, source) in input.files.unwrap_or_default() {
        files.retain(|f| f["path"] != path);
        if let Some(source) = source {
            let data = storage
                .put_blob(Request::new(PutBlobRequest {
                    data: source.into_bytes(),
                }))
                .await?
                .into_inner();
            files.push(json!({"path":path,"data":{"sha256":data.sha256,"type":"text/plain"}}));
        }
    }
    if !files.iter().any(|f| f["path"] == entry) {
        return Err(Status::invalid_argument("Entry file missing"));
    }
    next["saved"] = json!(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis()
    );
    versions.push(next);
    let number = versions.len();
    if let Some(origin) = input.origin_id {
        body["originId"] = origin.into()
    }
    let id = input.id;
    let revision = write(
        storage,
        DocumentKind::Artifact,
        &id,
        input.expected_revision,
        Some(&body),
    )
    .await?;
    Ok(json!({"id":id,"revision":revision,"version":number,"path":format!("/artifacts/{id}")}))
}

pub(super) async fn delete_artifact(storage: &Storage, input: Revision) -> Output {
    write(
        storage,
        DocumentKind::Artifact,
        &input.id,
        input.expected_revision,
        None,
    )
    .await?;
    Ok(json!({}))
}

pub(super) async fn promote_artifact(storage: &Storage, input: Promote) -> Output {
    let build = shells::Catalog(storage.db.clone())
        .promote_artifact_version(Request::new(PromoteArtifactVersionRequest {
            id: input.id,
            version_id: input.version.to_string(),
            expected_revision: input.expected_revision.to_string(),
        }))
        .await?
        .into_inner()
        .build
        .ok_or_else(|| Status::internal("Missing build"))?;
    Ok(json!({"id":build.id,"status":build.status}))
}
