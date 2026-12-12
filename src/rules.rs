use crate::{OWNER, bridge, events, internal, launch, push, rpc::Binding};
use serde_json::{Value, json};
use sqlx::PgPool;
use tonic::Status;
use uuid::Uuid;

fn invalid() -> Status {
    Status::invalid_argument("Invalid notification rule")
}
fn binding<'a>(bindings: &'a [Binding], p: &Value) -> Result<&'a Binding, Status> {
    let b = bindings
        .iter()
        .find(|b| p["server"] == b.alias)
        .ok_or_else(|| Status::permission_denied("Unknown server"))?;
    let event = &p["event"];
    bridge::authorize(b, "events/stream", event)?;
    let name = event["name"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(invalid)?;
    if b.connection_id == "artifacts" {
        events::validate(name, &event["arguments"])?;
    }
    Ok(b)
}

pub async fn manage(
    db: &PgPool,
    installation: Uuid,
    action: &str,
    p: Value,
    bindings: &[Binding],
) -> Result<Value, Status> {
    let id = p["id"].as_str().filter(|s| !s.is_empty() && s.len() <= 128);
    match action {
        "list" => {
            let rows: Vec<Value> = sqlx::query_scalar(
                "SELECT definition FROM notification_rules WHERE installation_id=$1 ORDER BY id",
            )
            .bind(installation)
            .fetch_all(db)
            .await
            .map_err(internal)?;
            return Ok(json!({"rules":rows}));
        }
        "unsubscribe" => {
            if p.get("id").is_some() && id.is_none() {
                return Err(invalid());
            }
            sqlx::query("DELETE FROM notification_rules WHERE installation_id=$1 AND ($2::text IS NULL OR id=$2)").bind(installation).bind(id).execute(db).await.map_err(internal)?;
        }
        "subscribe" => {
            let id = id.ok_or_else(invalid)?;
            let b = binding(bindings, &p)?;
            let n = &p["notification"];
            if p.to_string().len() > 16384
                || !n["title"].as_str().is_some_and(|s| !s.trim().is_empty())
                || n.get("url").is_some_and(|v| !v.as_str().is_some_and(local))
            {
                return Err(invalid());
            }
            let mut tx = db.begin().await.map_err(internal)?;
            sqlx::query("DELETE FROM notification_rules WHERE installation_id=$1 AND id=$2")
                .bind(installation)
                .bind(id)
                .execute(&mut *tx)
                .await
                .map_err(internal)?;
            sqlx::query("INSERT INTO notification_rules(installation_id,id,server,connection_id,definition,cursor)
              VALUES($1,$2,$3,$4,$5,CASE WHEN $4='artifacts' THEN (SELECT coalesce(max(seq),0)::text FROM store_events) END)")
              .bind(installation).bind(id).bind(&b.alias).bind(&b.connection_id).bind(&p).execute(&mut *tx).await.map_err(internal)?;
            tx.commit().await.map_err(internal)?;
        }
        _ => return Err(invalid()),
    }
    Ok(json!({}))
}

pub async fn permitted(db: &PgPool, installation: Uuid, id: &str) -> anyhow::Result<bool> {
    let row:Option<(Value,Value,String)>=sqlx::query_as("SELECT d.body->'versions'->(b.version-1),r.definition,r.connection_id
      FROM notification_rules r JOIN installations i ON i.id=r.installation_id
      JOIN documents d ON d.id=i.artifact_id AND d.kind='artifact' AND d.owner_id=i.owner_id
      JOIN origins o ON o.id=d.origin_id JOIN promotions pr ON pr.artifact_id=d.id JOIN builds b ON b.id=pr.active
      WHERE i.owner_id=$1 AND i.id=$2 AND r.id=$3 AND i.paired AND i.expires_at>now()
      AND (o.origin=i.origin OR replace(o.origin,'://','://'||$4)=i.origin)
      AND (r.connection_id='artifacts' OR EXISTS(
        SELECT FROM documents c LEFT JOIN connection_oauth a ON a.owner_id=c.owner_id AND a.connection_id=c.id
        WHERE c.owner_id=i.owner_id AND c.kind='connection' AND c.id::text=r.connection_id
        AND (c.body->>'auth'='none' OR a.status='authorized')))")
      .bind(OWNER).bind(installation).bind(id).bind(crate::pwa::prefix()).fetch_optional(db).await?;
    let Some((version, p, connection)) = row else {
        return Ok(false);
    };
    Ok(version["pwa"]["enabled"] == true
        && binding(&launch::bindings(&version)?, &p).is_ok_and(|b| b.connection_id == connection))
}

fn local(s: &str) -> bool {
    s.starts_with('/')
        && !s.starts_with("//")
        && !s.contains('\\')
        && !s.chars().any(char::is_control)
}
fn render(mut s: &str, event: &Value, limit: usize) -> String {
    let mut out = String::new();
    while let Some((text, tail)) = s.split_once("{{") {
        let Some((key, rest)) = tail.split_once("}}") else {
            break;
        };
        out.push_str(text);
        let v = key.trim().split('.').fold(event, |v, k| &v[k]);
        match v {
            Value::String(value) => out.extend(value.chars().take(limit)),
            Value::Number(_) | Value::Bool(_) => out.push_str(&v.to_string()),
            _ => {}
        }
        s = rest;
        if out.len() >= limit {
            break;
        }
    }
    out.extend(s.chars().take(limit));
    out.retain(|c| !c.is_control() || matches!(c, '\n' | '\t'));
    let end = out.floor_char_boundary(limit);
    out.truncate(end);
    out
}

pub async fn deliver(
    db: &PgPool,
    installation: Uuid,
    id: &str,
    definition: &Value,
    generation: &str,
    event: &Value,
    dedup: &str,
) -> anyhow::Result<()> {
    let n = &definition["notification"];
    let text = |key: &str, limit| render(n[key].as_str().unwrap_or_default(), event, limit);
    let url = text("url", 512);
    let payload = json!({"title":text("title",192),"body":text("body",1024),"tag":text("tag",128),"url":if local(&url){&url}else{"/"}});
    push::enqueue(db, installation, id, generation, dedup, &payload).await
}

async fn tick(db: &PgPool) -> anyhow::Result<()> {
    let rules:Vec<(Uuid,String,Value,String,String)>=sqlx::query_as("SELECT installation_id,id,definition,cursor,updated_at::text FROM notification_rules WHERE connection_id='artifacts'").fetch_all(db).await?;
    for (installation, id, p, cursor, version) in rules {
        let rows:Vec<(i64,Value)>=sqlx::query_as("SELECT seq,event FROM store_events WHERE owner_id=$1 AND seq>$2 ORDER BY seq LIMIT 256")
            .bind(OWNER).bind(cursor.parse::<i64>()?).fetch_all(db).await?;
        let Some((through, _)) = rows.last() else {
            continue;
        };
        let filter = &p["event"];
        let mut failed = false;
        for (seq, event) in &rows {
            if events::matches(
                event,
                filter["name"].as_str().unwrap_or_default(),
                &filter["arguments"],
            ) && permitted(db, installation, &id).await?
                && deliver(db, installation, &id, &p, &version, event, &seq.to_string())
                    .await
                    .is_err()
            {
                failed = true;
                break;
            }
        }
        if !failed {
            sqlx::query("UPDATE notification_rules SET cursor=$1 WHERE installation_id=$2 AND id=$3 AND updated_at::text=$4 AND cursor=$5")
                .bind(through.to_string()).bind(installation).bind(id).bind(version).bind(cursor).execute(db).await?;
        }
    }
    Ok(())
}

pub async fn run(db: PgPool) {
    let mut cleanup = tokio::time::interval(std::time::Duration::from_secs(600));
    loop {
        tokio::select! {
            _=cleanup.tick()=>{
                for sql in ["DELETE FROM installations WHERE expires_at<=now()","DELETE FROM store_events WHERE created_at<now()-interval '30 days'"]{
                    if let Err(e)=sqlx::query(sql).execute(&db).await{eprintln!("retention: {e}")}
                }
            }
            _=tokio::time::sleep(std::time::Duration::from_secs(1))=>if let Err(e)=tick(&db).await{eprintln!("notification rules: {e}")}
        }
    }
}

#[test]
fn template_values_are_literal_and_clicks_local() {
    let event = json!({"after":{"title":"{{secret}}"},"secret":"oops","id":"/elsewhere"});
    assert_eq!(
        render("New: {{after.title}}", &event, 64),
        "New: {{secret}}"
    );
    assert!(!local(&render("/{{id}}", &event, 128)));
    assert!(!local("/\\elsewhere"));
}
