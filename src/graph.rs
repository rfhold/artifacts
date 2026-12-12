use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::{Postgres, Transaction};
use std::collections::{BTreeMap, HashMap};
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Pin {
    artifact_id: String,
    version: i32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Version {
    #[serde(default)]
    config: BTreeMap<String, serde_json::Value>,
    shell_id: String,
    entry: String,
    files: Vec<File>,
    #[serde(default)]
    imports: BTreeMap<String, Pin>,
    #[serde(default)]
    exports: BTreeMap<String, String>,
}
#[derive(Deserialize)]
struct File {
    path: String,
    data: Data,
}
#[derive(Deserialize)]
struct Data {
    sha256: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Module {
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    config: BTreeMap<String, serde_json::Value>,
    entry: String,
    shell_id: String,
    imports: BTreeMap<String, String>,
    exports: BTreeMap<String, String>,
    pub files: BTreeMap<String, String>,
}
#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Graph {
    #[serde(skip)]
    pub digest: String,
    pub shell_id: String,
    root: String,
    pub modules: BTreeMap<String, Module>,
}

fn alias(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

pub async fn validate_latest(tx: &mut Transaction<'_, Postgres>, id: &str) -> Result<()> {
    let id = Uuid::parse_str(id)?;
    let version:serde_json::Value=sqlx::query_scalar("SELECT body->'versions'->-1 FROM documents WHERE owner_id=$1 AND kind='artifact' AND id=$2")
        .bind(crate::OWNER).bind(id).fetch_one(&mut **tx).await?;
    let v: Version = serde_json::from_value(version)?;
    for (name, path) in v.exports {
        ensure!(
            (name == "." || name.split('/').all(alias)) && v.files.iter().any(|f| f.path == path),
            "Invalid export {name}: {path}"
        );
    }
    if !v.imports.is_empty() {
        sqlx::query("LOCK TABLE artifact_imports IN SHARE ROW EXCLUSIVE MODE")
            .execute(&mut **tx)
            .await?;
    }
    for (name, pin) in v.imports {
        let dep = Uuid::parse_str(&pin.artifact_id)?;
        ensure!(
            alias(&name) && dep != id && pin.version > 0,
            "Invalid import {name}"
        );
        let available:Option<i32>=sqlx::query_scalar("SELECT jsonb_array_length(body->'versions') FROM documents WHERE owner_id=$1 AND kind='artifact' AND id=$2 FOR KEY SHARE")
            .bind(crate::OWNER).bind(dep).fetch_optional(&mut **tx).await?;
        ensure!(
            available.unwrap_or(0) >= pin.version,
            "Missing version for import {name}"
        );
        let cycle: bool = sqlx::query_scalar(
            "WITH RECURSIVE deps(id) AS (
                SELECT $1::uuid UNION
                SELECT dependency FROM artifact_imports JOIN deps ON consumer=deps.id
            ) SELECT EXISTS(SELECT FROM deps WHERE id=$2)",
        )
        .bind(dep)
        .bind(id)
        .fetch_one(&mut **tx)
        .await?;
        ensure!(!cycle, "Circular import through {name}");
        sqlx::query("INSERT INTO artifact_imports VALUES ($1,$2) ON CONFLICT DO NOTHING")
            .bind(id)
            .bind(dep)
            .execute(&mut **tx)
            .await?;
    }
    Ok(())
}

pub async fn resolve(tx: &mut Transaction<'_, Postgres>, id: &str, version: i32) -> Result<Graph> {
    let root = (Uuid::parse_str(id)?, version);
    let mut graph = Graph {
        root: "m0".into(),
        ..Default::default()
    };
    let mut pending = vec![root];
    let mut keys = HashMap::from([(root, graph.root.clone())]);
    let mut files_count = 0;
    // Immutable pins can only point to previously saved versions.
    while let Some((id, version)) = pending.pop() {
        ensure!(version > 0, "Invalid version");
        let json:Option<serde_json::Value>=sqlx::query_scalar("SELECT body->'versions'->($3::int-1) FROM documents WHERE owner_id=$1 AND kind='artifact' AND id=$2")
            .bind(crate::OWNER).bind(id).bind(version).fetch_optional(&mut **tx).await?.flatten();
        let v: Version = serde_json::from_value(json.context("Artifact version not found")?)?;
        if graph.modules.is_empty() {
            graph.shell_id = v.shell_id.clone();
        }
        let mut imports = BTreeMap::new();
        for (name, pin) in v.imports {
            let dep = (Uuid::parse_str(&pin.artifact_id)?, pin.version);
            let key = format!("m{}", keys.len());
            let key = keys.entry(dep).or_insert_with(|| {
                pending.push(dep);
                key
            });
            imports.insert(name, key.clone());
            ensure!(keys.len() <= 128, "Too many modules");
        }
        files_count += v.files.len();
        ensure!(files_count <= 2048, "Too many source files");
        let files = v
            .files
            .into_iter()
            .map(|f| (f.path, f.data.sha256))
            .collect();
        graph.modules.insert(
            keys[&(id, version)].clone(),
            Module {
                config: if (id, version) == root {
                    v.config
                } else {
                    BTreeMap::new()
                },
                shell_id: v.shell_id,
                entry: v.entry,
                exports: v.exports,
                files,
                imports,
            },
        );
    }
    let mut hash = Sha256::new();
    hash.update(match graph.shell_id.as_str() {
        "solid-v0" => env!("solid-v0"),
        "svelte-v0" => env!("svelte-v0"),
        _ => anyhow::bail!("Select a supported shell before building"),
    });
    hash.update(serde_json::to_vec(&graph)?);
    graph.digest = format!("{:x}", hash.finalize());
    Ok(graph)
}
