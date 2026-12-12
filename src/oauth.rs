mod provider;

use crate::{
    OWNER, internal,
    rpc::{connection_service_server::ConnectionService, *},
};
use axum::{
    extract::{Query, State},
    response::{Html, IntoResponse},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use provider::{Grant, Registration};
use ring::{
    aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey},
    rand::{SecureRandom, SystemRandom},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Postgres, Transaction};
use std::{
    env,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tonic::{Request, Response, Status};
use uuid::Uuid;

#[derive(Clone)]
pub struct Service {
    db: PgPool,
    key: Arc<LessSafeKey>,
    http: reqwest::Client,
    pub(crate) mcp_http: reqwest::Client,
    callback: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Remote {
    endpoint: String,
    auth: String,
    display_name: String,
    requested_scopes: Vec<String>,
}

#[derive(Serialize, Deserialize)]
struct Secrets {
    #[serde(default)]
    pending_client: Option<Registration>,
    client: Registration,
    verifier: Option<String>,
    grant: Option<Grant>,
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}
fn random<const N: usize>() -> Result<[u8; N], Status> {
    let mut bytes = [0; N];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| Status::internal("Random source unavailable"))?;
    Ok(bytes)
}
fn uuid(s: &str) -> Result<Uuid, Status> {
    Uuid::parse_str(s).map_err(|_| Status::invalid_argument("Invalid ID"))
}
fn missing() -> Status {
    Status::not_found("Connection or authorization flow not found")
}

impl Service {
    pub fn new(db: PgPool) -> anyhow::Result<Self> {
        use std::{fs, io::Write, os::unix::fs::OpenOptionsExt};
        let path = env::var("OAUTH_KEY_PATH").unwrap_or_else(|_| ".oauth.key".into());
        let callback = env::var("OAUTH_CALLBACK_URL")
            .unwrap_or_else(|_| "http://localhost:8080/oauth/callback".into());
        anyhow::ensure!(
            provider::url(&callback)?.path() == "/oauth/callback",
            "Invalid callback path"
        );
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
        {
            Ok(mut file) => {
                file.write_all(&random::<32>()?)?;
                file.sync_all()?
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => (),
            Err(err) => return Err(err.into()),
        }
        let key = UnboundKey::new(&AES_256_GCM, &fs::read(path)?)
            .map_err(|_| anyhow::anyhow!("Invalid OAuth key"))?;
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(10))
            .build()?;
        Ok(Self {
            db,
            mcp_http: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .retry(reqwest::retry::never())
                .connect_timeout(Duration::from_secs(10))
                .build()?,
            key: Arc::new(LessSafeKey::new(key)),
            http,
            callback,
        })
    }

    fn seal(&self, id: Uuid, secrets: &Secrets) -> Result<Vec<u8>, Status> {
        let nonce = random::<12>()?;
        let mut bytes = serde_json::to_vec(secrets).map_err(internal)?;
        self.key
            .seal_in_place_append_tag(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(id.as_bytes()),
                &mut bytes,
            )
            .map_err(|_| Status::internal("Cannot encrypt credentials"))?;
        Ok([nonce.as_slice(), &bytes].concat())
    }

    fn open(&self, id: Uuid, mut bytes: Vec<u8>) -> Result<Secrets, Status> {
        let invalid = || Status::internal("Cannot read credentials. Check the OAuth key.");
        let (nonce, data) = bytes.split_at_mut_checked(12).ok_or_else(invalid)?;
        let plaintext = self
            .key
            .open_in_place(
                Nonce::try_assume_unique_for_key(nonce).map_err(|_| invalid())?,
                Aad::from(id.as_bytes()),
                data,
            )
            .map_err(|_| invalid())?;
        serde_json::from_slice(plaintext).map_err(|_| invalid())
    }

    // Serialize callbacks and refresh-token rotation with configuration edits.
    async fn lock(
        &self,
        id: Uuid,
    ) -> Result<(Transaction<'_, Postgres>, Remote, Option<Secrets>), Status> {
        let mut tx = self.db.begin().await.map_err(internal)?;
        let body:serde_json::Value=sqlx::query_scalar("SELECT body FROM documents WHERE owner_id=$1 AND kind='connection' AND id=$2 FOR UPDATE")
            .bind(OWNER).bind(id).fetch_optional(&mut *tx).await.map_err(internal)?.ok_or_else(missing)?;
        let encrypted: Option<Vec<u8>> = sqlx::query_scalar(
            "SELECT secrets FROM connection_oauth WHERE owner_id=$1 AND connection_id=$2",
        )
        .bind(OWNER)
        .bind(id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(internal)?;
        Ok((
            tx,
            serde_json::from_value(body).map_err(internal)?,
            encrypted.map(|b| self.open(id, b)).transpose()?,
        ))
    }

    async fn complete(&self, query: Callback) -> Result<(), Status> {
        let hash = Sha256::digest(query.state).to_vec();
        let id: Uuid = sqlx::query_scalar(
            "SELECT connection_id FROM connection_oauth WHERE owner_id=$1 AND state_hash=$2",
        )
        .bind(OWNER)
        .bind(&hash)
        .fetch_optional(&self.db)
        .await
        .map_err(internal)?
        .ok_or_else(missing)?;
        let (mut tx, remote, secrets) = self.lock(id).await?;
        let mut secrets = secrets.ok_or_else(missing)?;
        let valid:bool=sqlx::query_scalar("SELECT expires_at>clock_timestamp() FROM connection_oauth WHERE owner_id=$1 AND connection_id=$2 AND state_hash=$3 AND status='pending'")
            .bind(OWNER).bind(id).bind(hash).fetch_optional(&mut *tx).await.map_err(internal)?.ok_or_else(missing)?;
        let verifier = secrets.verifier.take().ok_or_else(missing)?;
        let client = secrets.pending_client.take().unwrap_or_else(|| {
            let mut client = secrets.client.clone();
            client.scopes = remote.requested_scopes;
            client
        });
        let status = if !valid {
            "expired"
        } else if query.error.is_none()
            && client.accepts_issuer(query.iss.as_deref())
            && let Some(code) = query.code.filter(|s| !s.is_empty())
            && let Ok(grant) = client
                .exchange(&self.http, Some((&code, &verifier)), None, &client.scopes)
                .await
        {
            secrets.client = client;
            secrets.grant = Some(grant);
            "authorized"
        } else {
            "failed"
        };
        sqlx::query("UPDATE connection_oauth SET secrets=$3,state_hash=NULL,status=$4 WHERE owner_id=$1 AND connection_id=$2")
            .bind(OWNER).bind(id).bind(self.seal(id,&secrets)?).bind(status).execute(&mut *tx).await.map_err(internal)?;
        tx.commit().await.map_err(internal)?;
        if status != "authorized" {
            return Err(Status::unauthenticated("Authorization failed"));
        }
        Ok(())
    }

    fn connection(
        &self,
        id: Uuid,
        body: serde_json::Value,
        encrypted: Option<Vec<u8>>,
    ) -> Result<Connection, Status> {
        let remote: Remote = serde_json::from_value(body).map_err(internal)?;
        let grant = encrypted
            .map(|b| self.open(id, b))
            .transpose()?
            .and_then(|s| s.grant)
            .filter(|g| !g.expired() || g.refresh.is_some());
        Ok(Connection {
            id: id.to_string(),
            authorized: remote.auth == "none" || grant.is_some(),
            granted_scopes: grant.map(|g| g.scopes).unwrap_or_default(),
            target: Some(connection::Target::Remote(RemoteServer {
                display_name: remote.display_name,
                endpoint: remote.endpoint,
                auth: if remote.auth == "dcr" {
                    AuthMode::OauthDcr
                } else {
                    AuthMode::None
                } as i32,
                requested_scopes: remote.requested_scopes,
            })),
        })
    }
}

fn builtin() -> Connection {
    Connection {
        id: "artifacts".into(),
        authorized: true,
        granted_scopes: vec![],
        target: Some(connection::Target::Builtin(BuiltinServer {
            display_name: "Artifacts".into(),
        })),
    }
}

const CONNECTIONS: &str = "SELECT d.id,d.body,o.secrets FROM documents d
    LEFT JOIN connection_oauth o ON d.owner_id=o.owner_id AND d.id=o.connection_id
    WHERE d.owner_id=$1 AND d.kind='connection'";

#[derive(Deserialize)]
pub struct Callback {
    state: String,
    code: Option<String>,
    error: Option<String>,
    iss: Option<String>,
}
pub async fn callback(
    State(service): State<Service>,
    Query(query): Query<Callback>,
) -> impl IntoResponse {
    let message = if service.complete(query).await.is_ok() {
        "Authorized. You can close this tab."
    } else {
        "Authorization failed or expired. Return to MCP servers and try again."
    };
    (
        [
            ("cache-control", "no-store"),
            ("referrer-policy", "no-referrer"),
        ],
        Html(format!(
            "<title>Artifacts</title><p>{message}</p><script>history.replaceState(null,'','/oauth/callback');window.close()</script>"
        )),
    )
}

#[tonic::async_trait]
impl ConnectionService for Service {
    async fn list_connections(
        &self,
        req: Request<ListConnectionsRequest>,
    ) -> Result<Response<ListConnectionsResponse>, Status> {
        let req = req.into_inner();
        let limit = if req.limit == 0 {
            50
        } else {
            req.limit.min(200)
        } as usize;
        let mut connections = Vec::new();
        let after = match req.cursor.as_str() {
            "" => {
                connections.push(builtin());
                None
            }
            "artifacts" => None,
            id => Some(uuid(id)?),
        };
        let rows = sqlx::query_as(&format!(
            "{CONNECTIONS} AND ($2::uuid IS NULL OR d.id>$2) ORDER BY d.id LIMIT $3"
        ))
        .bind(OWNER)
        .bind(after)
        .bind((limit + 1 - connections.len()) as i64)
        .fetch_all(&self.db)
        .await
        .map_err(internal)?;
        for (id, body, secrets) in rows {
            if connections.len() == limit {
                return Ok(Response::new(ListConnectionsResponse {
                    next_cursor: connections[limit - 1].id.clone(),
                    connections,
                }));
            }
            connections.push(self.connection(id, body, secrets)?);
        }
        Ok(Response::new(ListConnectionsResponse {
            connections,
            next_cursor: String::new(),
        }))
    }

    async fn get_connection(
        &self,
        req: Request<GetConnectionRequest>,
    ) -> Result<Response<GetConnectionResponse>, Status> {
        let id = req.into_inner().id;
        let connection = if id == "artifacts" {
            builtin()
        } else {
            let (id, body, secrets) = sqlx::query_as(&format!("{CONNECTIONS} AND d.id=$2"))
                .bind(OWNER)
                .bind(uuid(&id)?)
                .fetch_optional(&self.db)
                .await
                .map_err(internal)?
                .ok_or_else(missing)?;
            self.connection(id, body, secrets)?
        };
        Ok(Response::new(GetConnectionResponse {
            connection: Some(connection),
        }))
    }

    async fn start_o_auth(
        &self,
        req: Request<StartOAuthRequest>,
    ) -> Result<Response<StartOAuthResponse>, Status> {
        let id = uuid(&req.into_inner().connection_id)?;
        let (mut tx, remote, existing) = self.lock(id).await?;
        if remote.auth != "dcr" {
            return Err(Status::failed_precondition("Select OAuth DCR first"));
        }
        let client = Registration::register(
            &self.http,
            &remote,
            &self.callback,
            existing
                .as_ref()
                .map(|s| s.pending_client.as_ref().unwrap_or(&s.client)),
        )
        .await?;
        let flow = Uuid::new_v4();
        let state = URL_SAFE_NO_PAD.encode(random::<32>()?);
        let verifier = URL_SAFE_NO_PAD.encode(random::<32>()?);
        let authorization_url = client.authorize(&state, &verifier)?;
        let mut secrets = existing.unwrap_or_else(|| Secrets {
            client: client.clone(),
            pending_client: None,
            grant: None,
            verifier: None,
        });
        secrets.pending_client = Some(client);
        secrets.verifier = Some(verifier);
        let seconds = now() + 600;
        sqlx::query("INSERT INTO connection_oauth(owner_id,connection_id,secrets,flow_id,state_hash,expires_at,status)
            VALUES ($1,$2,$3,$4,$5,to_timestamp($6),'pending')
            ON CONFLICT (owner_id,connection_id) DO UPDATE SET secrets=$3,flow_id=$4,state_hash=$5,expires_at=excluded.expires_at,status='pending'")
            .bind(OWNER).bind(id).bind(self.seal(id,&secrets)?).bind(flow).bind(Sha256::digest(state).to_vec()).bind(seconds as f64).execute(&mut *tx).await.map_err(internal)?;
        tx.commit().await.map_err(internal)?;
        Ok(Response::new(StartOAuthResponse {
            flow_id: flow.to_string(),
            authorization_url,
            expires_at: Some(prost_types::Timestamp { seconds, nanos: 0 }),
        }))
    }

    async fn get_o_auth_flow(
        &self,
        req: Request<GetOAuthFlowRequest>,
    ) -> Result<Response<GetOAuthFlowResponse>, Status> {
        let flow = uuid(&req.into_inner().flow_id)?;
        let status:String=sqlx::query_scalar("SELECT CASE WHEN status='pending' AND expires_at<=now() THEN 'expired' ELSE status END FROM connection_oauth WHERE owner_id=$1 AND flow_id=$2")
            .bind(OWNER).bind(flow).fetch_optional(&self.db).await.map_err(internal)?.ok_or_else(missing)?;
        let status = match status.as_str() {
            "pending" => AuthorizationStatus::Pending,
            "authorized" => AuthorizationStatus::Authorized,
            "expired" => AuthorizationStatus::Expired,
            _ => AuthorizationStatus::Failed,
        };
        Ok(Response::new(GetOAuthFlowResponse {
            status: status as i32,
            error_message: (status == AuthorizationStatus::Failed)
                .then(|| "Authorization declined or token exchange failed.".into()),
        }))
    }

    async fn disconnect_o_auth(
        &self,
        req: Request<DisconnectOAuthRequest>,
    ) -> Result<Response<DisconnectOAuthResponse>, Status> {
        let id = uuid(&req.into_inner().connection_id)?;
        let mut tx = self.db.begin().await.map_err(internal)?;
        sqlx::query(
            "SELECT id FROM documents WHERE owner_id=$1 AND kind='connection' AND id=$2 FOR UPDATE",
        )
        .bind(OWNER)
        .bind(id)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
        sqlx::query("DELETE FROM connection_oauth WHERE owner_id=$1 AND connection_id=$2")
            .bind(OWNER)
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
        tx.commit().await.map_err(internal)?;
        Ok(Response::new(DisconnectOAuthResponse {}))
    }

    async fn test_connection(
        &self,
        req: Request<TestConnectionRequest>,
    ) -> Result<Response<TestConnectionResponse>, Status> {
        let id = req.into_inner().connection_id;
        let server_name = if id == "artifacts" {
            "Artifacts".into()
        } else {
            let info = crate::remote::call(
                self,
                &id,
                "server/discover",
                serde_json::json!({}),
                crate::launch::Lease(&self.db, None),
            )
            .await?;
            info["_meta"]["io.modelcontextprotocol/serverInfo"]["name"]
                .as_str()
                .or_else(|| info["serverInfo"]["name"].as_str())
                .unwrap_or("MCP server")
                .into()
        };
        Ok(Response::new(TestConnectionResponse { server_name }))
    }
}

impl Service {
    pub(crate) async fn credentials(&self, id: &str) -> Result<(url::Url, Option<String>), Status> {
        let id = uuid(id)?;
        let (mut tx, remote, secrets) = self.lock(id).await?;
        let token = if remote.auth == "dcr" {
            let auth = || Status::unauthenticated("Authorize this server first");
            let mut secrets = secrets.ok_or_else(auth)?;
            let grant = secrets.grant.as_ref().ok_or_else(auth)?;
            if grant.expired() {
                let refreshed = secrets
                    .client
                    .exchange(&self.http, None, grant.refresh.as_deref(), &grant.scopes)
                    .await;
                secrets.grant = match refreshed {
                    Ok(value) => Some(value),
                    Err(e) if e.code() == tonic::Code::Unauthenticated => None,
                    Err(e) => return Err(e),
                };
                sqlx::query(
                    "UPDATE connection_oauth SET secrets=$3 WHERE owner_id=$1 AND connection_id=$2",
                )
                .bind(OWNER)
                .bind(id)
                .bind(self.seal(id, &secrets)?)
                .execute(&mut *tx)
                .await
                .map_err(internal)?;
                if secrets.grant.is_none() {
                    tx.commit().await.map_err(internal)?;
                    return Err(Status::unauthenticated("Grant expired. Authorize again."));
                }
            }
            secrets.grant.map(|g| g.access)
        } else {
            None
        };
        tx.commit().await.map_err(internal)?;
        Ok((provider::url(&remote.endpoint)?, token))
    }
}
