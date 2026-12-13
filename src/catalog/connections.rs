use super::*;

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Auth {
    None,
    Dcr,
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Remote {
    display_name: String,
    endpoint: String,
    auth: Auth,
    #[serde(default)]
    requested_scopes: Vec<String>,
    #[serde(default)]
    force_dcr: bool,
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct EditConnection {
    id: String,
    expected_revision: u32,
    remote: Remote,
}

fn builtin() -> Value {
    json!({"id":"artifacts","displayName":"Artifacts","builtin":true})
}

fn public(id: &str, revision: u32, body: &Value) -> Value {
    let endpoint = body["endpoint"]
        .as_str()
        .and_then(|s| url::Url::parse(s).ok())
        .filter(|u| matches!(u.scheme(), "http" | "https"))
        .map(|mut u| {
            let _ = u.set_username("");
            let _ = u.set_password(None);
            u.set_query(None);
            u.set_fragment(None);
            u.to_string()
        });
    json!({"id":id,"revision":revision,"displayName":body["displayName"],"endpoint":endpoint,
        "auth":body["auth"],"requestedScopes":body["requestedScopes"],
        "forceDcr":body["forceDcr"].as_bool().unwrap_or_default(),"builtin":false})
}

pub(super) async fn list_connections(storage: &Storage, _: Empty) -> Output {
    let mut rows = vec![builtin()];
    rows.extend(
        documents(storage, DocumentKind::Connection)
            .await?
            .into_iter()
            .map(|(id, rev, body)| public(&id, rev, &body)),
    );
    Ok(json!({"connections":rows}))
}

pub(super) async fn get_connection(storage: &Storage, input: Id) -> Output {
    if input.id == "artifacts" {
        return Ok(builtin());
    }
    let (rev, body) = document(storage, DocumentKind::Connection, &input.id).await?;
    Ok(public(&input.id, rev, &body))
}

async fn save(storage: &Storage, id: String, expected: u32, mut remote: Remote) -> Output {
    let endpoint = url::Url::parse(&remote.endpoint)
        .map_err(|_| Status::invalid_argument("Invalid endpoint"))?;
    if !matches!(endpoint.scheme(), "http" | "https")
        || !endpoint.username().is_empty()
        || endpoint.password().is_some()
        || endpoint.fragment().is_some()
        || remote.display_name.trim().is_empty()
    {
        return Err(Status::invalid_argument(
            "Specify a name and an HTTP(S) URL without credentials or a fragment",
        ));
    }
    remote.endpoint = endpoint.to_string();
    let body = json!(remote);
    let revision = write(
        storage,
        DocumentKind::Connection,
        &id,
        expected,
        Some(&body),
    )
    .await?;
    Ok(public(&id, revision, &body))
}

pub(super) async fn create_connection(storage: &Storage, input: Remote) -> Output {
    save(storage, uuid::Uuid::new_v4().to_string(), 0, input).await
}

fn editable(id: &str, revision: u32) -> Result<(), Status> {
    if id == "artifacts" {
        return Err(Status::permission_denied(
            "The built-in connection is read-only",
        ));
    }
    if revision == 0 || uuid::Uuid::parse_str(id).is_err() {
        return Err(Status::invalid_argument(
            "Existing connection ID and revision required",
        ));
    }
    Ok(())
}

pub(super) async fn update_connection(storage: &Storage, input: EditConnection) -> Output {
    editable(&input.id, input.expected_revision)?;
    save(storage, input.id, input.expected_revision, input.remote).await
}

pub(super) async fn delete_connection(storage: &Storage, input: Revision) -> Output {
    editable(&input.id, input.expected_revision)?;
    write(
        storage,
        DocumentKind::Connection,
        &input.id,
        input.expected_revision,
        None,
    )
    .await?;
    Ok(json!({}))
}

pub(super) async fn test_connection(storage: &Storage, input: Id) -> Output {
    if input.id == "artifacts" {
        return Ok(json!({"serverName":"artifacts"}));
    }
    let service = crate::oauth::Service::new(storage.db.clone()).map_err(crate::internal)?;
    let result = service
        .test_connection(Request::new(TestConnectionRequest {
            connection_id: input.id,
        }))
        .await?
        .into_inner();
    Ok(json!({"serverName":result.server_name}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_connection_metadata() {
        let value = public(
            "id",
            1,
            &json!({"displayName":"test","endpoint":"https://user:secret@host/mcp?token=secret#secret","oauth":{"access":"secret"}}),
        );
        assert_eq!(value["endpoint"], "https://host/mcp");
        assert!(!value.to_string().contains("secret"));
        assert!(editable("artifacts", 1).is_err());
        assert!(editable(&uuid::Uuid::new_v4().to_string(), 0).is_err());
    }
}
