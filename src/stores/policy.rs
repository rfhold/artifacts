use super::*;
use std::collections::{HashMap, HashSet};

#[derive(Clone, Default, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Rules {
    artifact_field: Option<String>,
    author_field: Option<String>,
    visibility_field: Option<String>,
    parent: Option<Parent>,
}

#[derive(Clone, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Parent {
    collection: String,
    field: String,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Roles {
    collections: HashMap<String, Rules>,
    grants: HashMap<String, Vec<Grant>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Grant {
    collection: Option<String>,
    prefix: Option<String>,
    operations: Vec<String>,
    scope: Scope,
    fields: Option<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Scope {
    Own,
    Shared,
    All,
}

#[derive(Default)]
pub(super) struct Policy {
    actor: String,
    pub owner: bool,
    pub admin: bool,
    roles: Roles,
    assigned: Vec<String>,
    pub(super) audience: HashSet<String>,
}

pub(super) fn denied() -> Status {
    Status::permission_denied("Store operation denied")
}

pub(super) fn require(ok: bool) -> Result<()> {
    ok.then_some(()).ok_or_else(denied)
}

impl Policy {
    pub fn new(actor: &str, principal: Option<&str>, acl: &Value, admin: bool) -> Result<Self> {
        require(!actor.is_empty() && principal.is_some_and(|p| !p.is_empty() && p != "public"))?;
        let owner = principal == Some(actor);
        let roles: Roles = acl
            .get("roles")
            .cloned()
            .map(serde_json::from_value)
            .transpose()
            .map_err(|_| denied())?
            .unwrap_or_default();
        let mut assigned = vec![];
        for key in std::iter::once(actor).chain((actor != "public").then_some("authenticated")) {
            if let Some(names) = acl["assignments"][key].as_array() {
                assigned.extend(names.iter().filter_map(Value::as_str).map(String::from));
            }
        }
        let admin = owner || (admin && actor != "public");
        require(admin || assigned.iter().any(|name| roles.grants.contains_key(name)))?;
        Ok(Self {
            actor: actor.into(),
            owner,
            admin,
            roles,
            assigned,
            audience: HashSet::new(),
        })
    }

    pub async fn load_audience(&mut self, db: &sqlx::PgPool) -> Result<()> {
        if self
            .roles
            .collections
            .values()
            .any(|r| r.artifact_field.is_some())
        {
            let limit = guest::active().then_some((guest::IPC / 36) as i64);
            let audience = sqlx::query_scalar::<_, String>(
                "SELECT id::text FROM documents WHERE owner_id=$1 AND kind='artifact'
                 AND can_access(principal,acl,$2,'view') LIMIT $3",
            )
            .bind(OWNER)
            .bind(&self.actor)
            .bind(limit.map(|n| n + 1))
            .fetch_all(db)
            .await
            .map_err(internal)?;
            if limit.is_some_and(|n| audience.len() as i64 > n) {
                return Err(guest::oversized());
            }
            self.audience = audience.into_iter().collect();
        }
        Ok(())
    }

    fn grants(&self) -> impl Iterator<Item = &Grant> {
        self.assigned
            .iter()
            .filter_map(|name| self.roles.grants.get(name))
            .flatten()
    }

    pub fn can_list(&self, objects: bool, target: &str) -> bool {
        self.owner
            || self.grants().any(|g| {
                g.operations.iter().any(|op| op == "read")
                    && match (objects, &g.collection, &g.prefix) {
                        (false, Some(collection), None) => collection == target,
                        (true, None, Some(prefix)) => {
                            target.starts_with(prefix) || prefix.starts_with(target)
                        }
                        _ => false,
                    }
            })
    }

    pub fn permits(
        &self,
        objects: bool,
        path: &str,
        op: &str,
        guard: &Value,
        changed: &[&str],
    ) -> bool {
        let own =
            !self.actor.is_empty() && self.actor != "public" && guard["creator"] == self.actor;
        let private = guard["private"] == true;
        if private && !own {
            return false;
        }
        if !objects {
            let configured = path
                .split_once('/')
                .and_then(|(c, _)| self.roles.collections.get(c))
                .and_then(|r| r.artifact_field.as_deref());
            let pinned = guard["rules"]["artifactField"].as_str();
            if configured != pinned
                || (pinned.is_some()
                    && !guard["artifact"]
                        .as_str()
                        .is_some_and(|id| self.audience.contains(id)))
            {
                return false;
            }
        }
        self.owner
            || self.grants().any(|g| {
                let target = match (objects, &g.collection, &g.prefix) {
                    (true, None, Some(prefix)) => path.starts_with(prefix),
                    (false, Some(name), None) => {
                        path.split_once('/').is_some_and(|(c, _)| c == name)
                    }
                    _ => false,
                };
                target
                    && g.operations.iter().any(|s| s == op)
                    && match g.scope {
                        Scope::Own => own,
                        Scope::Shared => !private,
                        Scope::All => true,
                    }
                    && (op != "update"
                        || g.fields.as_ref().is_none_or(|fields| {
                            !objects && changed.iter().all(|k| fields.iter().any(|f| f == k))
                        }))
            })
    }

    pub fn creator(&self) -> Value {
        json!({"creator": (self.actor != "public").then_some(&self.actor)})
    }

    pub fn prepare(&self, item: &mut Item, prior: Option<&Item>) -> Result<()> {
        let (collection, _) = required(item.path.split_once('/'))?;
        let rules = if let Some(pinned) = prior.and_then(|p| p.guard().get("rules")) {
            serde_json::from_value(pinned.clone()).map_err(|_| denied())?
        } else {
            self.roles
                .collections
                .get(collection)
                .cloned()
                .unwrap_or_default()
        };
        let mut guard = prior.map_or_else(|| self.creator(), |p| p.guard().clone());
        let mut fields = item.fields()?;
        require(fields.is_object())?;
        if let Some(key) = &rules.author_field {
            require(guard["creator"].is_string())?;
            if let Some(author) = fields.get(key) {
                require(author == &guard["creator"])?;
            }
            fields[key] = guard["creator"].clone();
        }
        let old = prior.map(Item::fields).transpose()?.unwrap_or(Value::Null);
        if let Some(key) = &rules.artifact_field {
            let id = fields[key].as_str().ok_or_else(denied)?;
            require(prior.is_none() || guard["artifact"] == id)?;
            guard["artifact"] = json!(id);
        }
        if let Some(key) = &rules.visibility_field {
            require(
                self.actor != "public"
                    && matches!(fields[key].as_str(), Some("private" | "shared")),
            )?;
            if old[key] != fields[key] {
                require(guard["creator"] == self.actor)?;
            }
            guard["private"] = json!(fields[key] == "private");
        }
        if let Some(parent) = &rules.parent {
            let id = fields[&parent.field].as_str().ok_or_else(denied)?;
            schema::segment(id)?;
            schema::segment(&parent.collection)?;
            require(prior.is_none() || old[&parent.field] == id)?;
            guard["parent"] = json!(format!("{}/{id}", parent.collection));
        }
        guard["rules"] = json!(rules);
        let changed: Vec<_> = fields
            .as_object()
            .into_iter()
            .chain(old.as_object())
            .flat_map(|o| o.keys())
            .filter(|k| fields.get(*k) != old.get(*k))
            .map(String::as_str)
            .collect();
        if let Some(old) = prior {
            require(self.permits(false, &item.path, "update", old.guard(), &changed))?;
        }
        require(self.permits(
            false,
            &item.path,
            if prior.is_some() { "update" } else { "create" },
            &guard,
            &changed,
        ))?;
        item.extra.insert("guard".into(), guard);
        item.data = Value::String(fields.to_string());
        Ok(())
    }
}

impl Item {
    pub(super) fn guard(&self) -> &Value {
        self.extra.get("guard").unwrap_or(&Value::Null)
    }
}

impl Body {
    pub(super) fn event_visible(&self, event: &Value, guards: &Value) -> bool {
        if event["name"] == "schema.updated" {
            return self.policy.admin;
        }
        let Some(chains) = guards.as_array() else {
            return false;
        };
        let mut found = false;
        for chain in chains {
            let Some(entries) = chain.as_array() else {
                return false;
            };
            for entry in entries {
                let Some(path) = entry["path"].as_str() else {
                    return false;
                };
                if !self
                    .policy
                    .permits(self.kind == "objects", path, "read", &entry["guard"], &[])
                    || self.item(path).is_ok_and(|item| !self.allows(item, "read"))
                {
                    return false;
                }
                found = true;
            }
        }
        found
    }

    pub(super) fn allows(&self, item: &Item, op: &str) -> bool {
        self.policy
            .permits(self.kind == "objects", &item.path, op, item.guard(), &[])
            && self.parents_allowed(item)
    }

    pub(super) fn parents_allowed<'a>(&'a self, item: &'a Item) -> bool {
        let mut guard = item.guard();
        for _ in 0..32 {
            let Some(path) = guard["parent"].as_str() else {
                return true;
            };
            let Ok(parent) = self.item(path) else {
                return false;
            };
            if let Some(key) = parent.guard()["rules"]["artifactField"].as_str() {
                let expected = &parent.guard()["artifact"];
                if let Some(id) = item.guard().get("artifact") {
                    if id != expected {
                        return false;
                    }
                } else if !item
                    .fields()
                    .is_ok_and(|fields| fields.get(key).is_none_or(|v| v == expected))
                {
                    return false;
                }
            }
            if !self
                .policy
                .permits(false, path, "read", parent.guard(), &[])
            {
                return false;
            }
            guard = parent.guard();
        }
        false
    }

    pub(super) fn readable(&self, path: &str) -> Result<&Item> {
        self.item(path)
            .ok()
            .filter(|i| self.allows(i, "read"))
            .ok_or_else(|| Status::not_found("Item not found"))
    }
}

pub async fn event_allowed(db: &sqlx::PgPool, actor: &str, event: &Value) -> bool {
    let Some(id) = event["id"].as_str() else {
        return false;
    };
    let Ok(Some((principal, acl, admin, body, guards))) =
        sqlx::query_as::<_, (String, Value, bool, Value, Value)>(
            "SELECT d.principal,d.acl,can_access(d.principal,d.acl,$4,'admin'),d.body,e.guards
         FROM store_events e JOIN documents d ON d.owner_id=e.owner_id
           AND d.kind='store' AND d.id=(e.event->>'storeId')::uuid
         WHERE e.owner_id=$1 AND e.event->>'id'=$2 AND e.event=$3 AND e.guards IS NOT NULL",
        )
        .bind(OWNER)
        .bind(id)
        .bind(event)
        .bind(actor)
        .fetch_optional(db)
        .await
    else {
        return false;
    };
    let Ok(mut policy) = Policy::new(actor, Some(&principal), &acl, admin) else {
        return false;
    };
    if policy.load_audience(db).await.is_err() {
        return false;
    }
    let Ok(mut body) = serde_json::from_value::<Body>(body) else {
        return false;
    };
    body.policy = policy;
    body.event_visible(event, &guards)
}
