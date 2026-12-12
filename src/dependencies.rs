use crate::rpc::{Binding, BridgeOperation};
use anyhow::{Result, ensure};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{Postgres, Transaction};
use std::collections::BTreeMap;
use uuid::Uuid;

pub type Requirements = BTreeMap<String, Requirement>;

#[derive(Deserialize, Serialize, JsonSchema, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Requirement {
    kind: Kind,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    collections: Vec<String>,
    access: Vec<Access>,
}

#[derive(Deserialize, Serialize, JsonSchema, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Relational,
    Objects,
}

#[derive(Deserialize, Serialize, JsonSchema, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Access {
    Create,
    Read,
    Update,
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Pin {
    pub artifact_id: String,
    pub version: i32,
    #[serde(default)]
    pub requirements: Requirements,
    #[serde(default)]
    pub bindings: BTreeMap<String, String>,
}

pub fn validate(requirements: &Requirements) -> Result<()> {
    for (slot, r) in requirements {
        ensure!(
            crate::graph::alias(slot)
                && !r.access.is_empty()
                && r.access
                    .iter()
                    .enumerate()
                    .all(|(i, op)| !r.access[..i].contains(op))
                && (r.kind == Kind::Objects) == r.collections.is_empty()
                && r.collections.iter().enumerate().all(|(i, c)| !c.is_empty()
                    && c.trim() == c
                    && !c.contains('/')
                    && !r.collections[..i].contains(c)),
            "Invalid store requirement {slot}"
        );
    }
    Ok(())
}

impl Pin {
    pub async fn verify(&self, tx: &mut Transaction<'_, Postgres>) -> Result<()> {
        ensure!(self.version > 0, "Invalid dependency version");
        let source: Value = sqlx::query_scalar(
            "SELECT COALESCE(body->'versions'->($3::int-1)->'requirements','{}'::jsonb)
             FROM documents WHERE owner_id=$1 AND kind='artifact' AND id=$2
                AND jsonb_array_length(body->'versions') >= $3 FOR KEY SHARE",
        )
        .bind(crate::OWNER)
        .bind(Uuid::parse_str(&self.artifact_id)?)
        .bind(self.version)
        .fetch_one(&mut **tx)
        .await?;
        self.check(tx, source).await
    }

    async fn check(&self, tx: &mut Transaction<'_, Postgres>, source: Value) -> Result<()> {
        let expected: Requirements = serde_json::from_value(source)?;
        validate(&expected)?;
        ensure!(
            expected == self.requirements && expected.keys().eq(self.bindings.keys()),
            "Review the pinned version's store requirements and map each store"
        );
        for (slot, r) in expected {
            let store = Uuid::parse_str(&self.bindings[&slot])?;
            let spec: Value = sqlx::query_scalar(
                "SELECT jsonb_build_object('kind',body->'kind','collections',body->'schema'->'collections')
                 FROM documents WHERE owner_id=$1 AND kind='store' AND id=$2")
                .bind(crate::OWNER).bind(store).fetch_one(&mut **tx).await?;
            ensure!(
                spec["kind"] == serde_json::to_value(r.kind)?
                    && r.collections.iter().all(|name| spec["collections"]
                        .as_array()
                        .is_some_and(|cs| cs.iter().any(|c| c["name"] == name.as_str()
                            && c["schema"]["properties"]["artifactId"]["type"] == "string"))),
                "Incompatible store for {slot}: check kind, collections and artifactId field"
            );
        }
        Ok(())
    }
}

pub struct Grant {
    pub binding: Binding,
    pub import: String,
    store: String,
    requirement: Requirement,
}

pub fn grants(version: &Value) -> Result<Vec<Grant>> {
    let mut grants = Vec::new();
    if let Some(imports) = version["imports"].as_object() {
        for (name, value) in imports {
            if value.get("requirements").is_none() {
                continue;
            }
            let pin: Pin = serde_json::from_value(value.clone())?;
            for (slot, requirement) in pin.requirements {
                let Some(store) = pin.bindings.get(&slot) else {
                    anyhow::bail!("Missing mapping for {name}.{slot}");
                };
                grants.push(Grant {
                    import: name.clone(),
                    binding: Binding {
                        alias: format!("dep.{name}.{slot}"),
                        connection_id: "artifacts".into(),
                        operations: vec![BridgeOperation::CallTool as i32],
                        ..Default::default()
                    },
                    store: store.clone(),
                    requirement,
                });
            }
        }
    }
    Ok(grants)
}

impl Grant {
    // Old versions allowed arbitrary extra pin fields. Never grant on those alone.
    pub async fn verify(&self, db: &sqlx::PgPool, version: &Value) -> Result<()> {
        let pin: Pin = serde_json::from_value(version["imports"][&self.import].clone())?;
        let mut tx = db.begin().await?;
        pin.verify(&mut tx).await?;
        tx.commit().await?;
        Ok(())
    }

    pub fn allows(&self, artifact: &str, method: &str, params: &Value) -> bool {
        if method != "tools/call" {
            return false;
        }
        let r = &self.requirement;
        let a = &params["arguments"];
        let read = r.access.contains(&Access::Read);
        let write = |put: &Value| {
            let access = match put.get("expectedRevision") {
                None => Access::Create,
                Some(Value::String(_)) => Access::Update,
                _ => return false,
            };
            r.access.contains(&access)
        };
        let name = params["name"].as_str();
        if r.kind == Kind::Objects {
            return a["key"]["storeId"] == self.store
                && a["key"]["key"]
                    .as_str()
                    .is_some_and(|key| key.starts_with(&format!("{artifact}/")))
                && match name {
                    Some("put_object") => write(a),
                    Some("read_object") => read,
                    _ => false,
                };
        }
        if a["storeId"] != self.store {
            return false;
        }
        let collection = |v: &Value| r.collections.iter().any(|c| v == c);
        match name {
            Some("find_records") => {
                read && collection(&a["collection"])
                    && a["filters"].as_array().is_some_and(|filters| {
                        filters.iter().any(|f| {
                            f["field"] == "artifactId"
                                && f["comparison"] == 1
                                && f["valueJson"]
                                    .as_str()
                                    .and_then(|raw| serde_json::from_str::<String>(raw).ok())
                                    .as_deref()
                                    == Some(artifact)
                        })
                    })
            }
            Some("write_batch") => a["mutations"].as_array().is_some_and(|rows| {
                !rows.is_empty()
                    && rows.iter().all(|row| {
                        let put = &row["put"];
                        row.as_object().is_some_and(|obj| obj.len() == 1)
                            && write(put)
                            && collection(&put["key"]["collection"])
                            && put["key"]["id"]
                                .as_str()
                                .is_some_and(|id| id.starts_with(&format!("{artifact}:")))
                            && put["fieldsJson"]
                                .as_str()
                                .and_then(|s| serde_json::from_str::<Value>(s).ok())
                                .is_some_and(|fields| fields["artifactId"] == artifact)
                    })
            }),
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn grant(requirement: Value) -> Grant {
        grants(
            &json!({"imports":{"widget":{"artifactId":"library","version":1,
            "bindings":{"data":"store"},"requirements":{"data":requirement}}}}),
        )
        .unwrap()
        .pop()
        .unwrap()
    }

    #[test]
    fn create_only_cannot_replace_read_or_escape() {
        let g = grant(json!({"kind":"objects","access":["create"]}));
        let mut call =
            json!({"name":"put_object","arguments":{"key":{"storeId":"store","key":"app/snap"}}});
        assert!(g.allows("app", "tools/call", &call));
        assert!(!g.allows("other", "tools/call", &call));
        call["arguments"]["expectedRevision"] = json!("1");
        assert!(!g.allows("app", "tools/call", &call));
        call["name"] = json!("read_object");
        assert!(!g.allows("app", "tools/call", &call));

        let g = grant(json!({"kind":"relational","collections":["inbox"],"access":["create"]}));
        let put = json!({"put":{"key":{"collection":"inbox","id":"app:1"},"fieldsJson":"{\"artifactId\":\"app\"}"}});
        let check = |row: Value| {
            g.allows("app","tools/call",&json!({"name":"write_batch","arguments":{"storeId":"store","mutations":[put,row]}}))
        };
        assert!(check(put.clone()));
        assert!(!check(json!({"delete":put["put"]})));
        let mut replace = put.clone();
        replace["put"]["expectedRevision"] = json!("1");
        assert!(!check(replace));
        for (pointer, value) in [
            ("/put/key/id", "other:1"),
            ("/put/key/collection", "private"),
            ("/put/fieldsJson", r#"{"artifactId":"other"}"#),
        ] {
            let mut bad = put.clone();
            *bad.pointer_mut(pointer).unwrap() = json!(value);
            assert!(!check(bad));
        }
    }

    #[test]
    fn scoped_reads_require_consumer_equality() {
        let g = grant(json!({"kind":"relational","collections":["notes"],"access":["read"]}));
        let mut call = json!({"name":"find_records","arguments":{"storeId":"store","collection":"notes","filters":[{"field":"artifactId","comparison":1,"valueJson":"\"app\""}]}});
        assert!(g.allows("app", "tools/call", &call));
        assert!(!g.allows("other", "tools/call", &call));
        call["arguments"]["filters"][0]["comparison"] = json!(2);
        assert!(!g.allows("app", "tools/call", &call));
        call["arguments"]["filters"] = json!([]);
        assert!(!g.allows("app", "tools/call", &call));
    }
}
