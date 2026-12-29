mod provider;

use crate::{
    OWNER, access, internal,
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
    pins: Arc<std::collections::HashMap<Uuid, String>>,
    key: Arc<LessSafeKey>,
    http: reqwest::Client,
    pub(crate) mcp_http: reqwest::Client,
    pub(crate) known: crate::remote::Known,
    callback: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Remote {
    endpoint: String,
    auth: String,
    display_name: String,
    requested_scopes: Vec<String>,
    #[serde(default)]
    force_dcr: bool,
}

#[derive(Serialize, Deserialize)]
struct Secrets {
    #[serde(default)]
    pending_client: Option<Registration>,
    client: Registration,
    verifier: Option<String>,
    grant: Option<Grant>,
}

impl Secrets {
    fn disconnected(self) -> Self {
        Self {
            client: self.client,
            pending_client: None,
            verifier: None,
            grant: None,
        }
    }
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

fn callback_url() -> String {
    format!("{}/oauth/callback", crate::identity::origin())
}

pub fn client_metadata() -> serde_json::Value {
    provider::client_metadata(&callback_url())
}

fn associated_data(id: Uuid, actor: &str) -> Vec<u8> {
    let mut data = id.as_bytes().to_vec();
    // The explicitly mapped legacy owner retains the original ciphertext format.
    if actor != "default" {
        data.extend_from_slice(actor.as_bytes());
    }
    data
}

impl Service {
    fn check_pin(
        &self,
        id: Uuid,
        remote: &Remote,
        client: Option<&Registration>,
    ) -> Result<(), Status> {
        if let Some(pin) = self.pins.get(&id)
            && !(remote.auth == "dcr"
                && remote.force_dcr
                && client.is_some_and(|c| {
                    let input = format!("{}\n{}", remote.endpoint, c.client_id);
                    URL_SAFE_NO_PAD.encode(Sha256::digest(input)) == *pin
                }))
        {
            return Err(Status::failed_precondition(
                "OAuth registration does not match the operator pin",
            ));
        }
        Ok(())
    }

    pub fn new(db: PgPool) -> anyhow::Result<Self> {
        use std::{fs, io::Write, os::unix::fs::OpenOptionsExt};
        let path = env::var("OAUTH_KEY_PATH").unwrap_or_else(|_| ".oauth.key".into());
        let callback = env::var("OAUTH_CALLBACK_URL").unwrap_or_else(|_| callback_url());
        anyhow::ensure!(
            callback == callback_url() && provider::url(&callback)?.path() == "/oauth/callback",
            "OAUTH_CALLBACK_URL must match ARTIFACTS_ORIGIN/oauth/callback"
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
            pins: Arc::new(serde_json::from_str(
                &env::var("ARTIFACTS_OAUTH_PINS").unwrap_or_else(|_| "{}".into()),
            )?),
            mcp_http: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .retry(reqwest::retry::never())
                .connect_timeout(Duration::from_secs(10))
                .build()?,
            key: Arc::new(LessSafeKey::new(key)),
            known: Default::default(),
            http,
            callback,
        })
    }

    async fn actor(&self) -> Result<String, Status> {
        let actor = access::actor();
        if matches!(actor.as_str(), "" | "public")
            || (actor == "default"
                && !sqlx::query_scalar::<_, bool>(
                    "SELECT EXISTS(SELECT FROM users WHERE id='default' AND issuer=$1 AND subject=$2)",
                )
                .bind(env::var("OIDC_ISSUER").ok())
                .bind(env::var("ARTIFACTS_LEGACY_SUBJECT").ok().filter(|s| !s.is_empty()))
                .fetch_one(&self.db)
                .await
                .map_err(internal)?)
        {
            return Err(Status::unauthenticated("Sign in to use MCP connections"));
        }
        Ok(actor)
    }

    fn seal(&self, id: Uuid, actor: &str, secrets: &Secrets) -> Result<Vec<u8>, Status> {
        let nonce = random::<12>()?;
        let mut bytes = serde_json::to_vec(secrets).map_err(internal)?;
        self.key
            .seal_in_place_append_tag(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(associated_data(id, actor)),
                &mut bytes,
            )
            .map_err(|_| Status::internal("Cannot encrypt credentials"))?;
        Ok([nonce.as_slice(), &bytes].concat())
    }

    fn open(&self, id: Uuid, actor: &str, mut bytes: Vec<u8>) -> Result<Secrets, Status> {
        let invalid = || Status::internal("Cannot read credentials. Check the OAuth key.");
        let (nonce, data) = bytes.split_at_mut_checked(12).ok_or_else(invalid)?;
        let plaintext = self
            .key
            .open_in_place(
                Nonce::try_assume_unique_for_key(nonce).map_err(|_| invalid())?,
                Aad::from(associated_data(id, actor)),
                data,
            )
            .map_err(|_| invalid())?;
        serde_json::from_slice(plaintext).map_err(|_| invalid())
    }

    async fn authorized(
        &self,
        id: Uuid,
        actor: &str,
    ) -> Result<(Remote, Option<(Secrets, Uuid)>), Status> {
        let (body, secrets, grant_id): (serde_json::Value, Option<Vec<u8>>, Option<Uuid>) =
            sqlx::query_as(
                "SELECT d.body,o.secrets,o.grant_id FROM documents d
                 LEFT JOIN connection_oauth o ON o.owner_id=d.owner_id AND o.connection_id=d.id
                   AND o.actor=$3 AND o.status='authorized'
                 WHERE d.owner_id=$1 AND d.kind='connection' AND d.id=$2
                   AND can_access(d.principal,d.acl,$3,'view')",
            )
            .bind(OWNER)
            .bind(id)
            .bind(actor)
            .fetch_optional(&self.db)
            .await
            .map_err(internal)?
            .ok_or_else(missing)?;
        Ok((
            serde_json::from_value(body).map_err(internal)?,
            secrets
                .zip(grant_id)
                .map(|(b, grant_id)| self.open(id, actor, b).map(|s| (s, grant_id)))
                .transpose()?,
        ))
    }

    // Serialize callbacks and refresh-token rotation with configuration edits.
    async fn lock(
        &self,
        id: Uuid,
        actor: &str,
        required_status: Option<&str>,
        browser: Option<Vec<u8>>,
    ) -> Result<(Transaction<'_, Postgres>, Remote, Option<(Secrets, Uuid)>), Status> {
        access::allowed(&self.db, "connection", id, "view").await?;
        let mut tx = self.db.begin().await.map_err(internal)?;
        if required_status.is_none()
            && !crate::identity::lock_session(&mut tx, actor, browser)
                .await
                .map_err(internal)?
        {
            return Err(Status::unauthenticated("Sign in again"));
        }
        let body:serde_json::Value=sqlx::query_scalar("SELECT body FROM documents WHERE owner_id=$1 AND kind='connection' AND id=$2 AND can_access(principal,acl,$3,'view') FOR UPDATE")
            .bind(OWNER).bind(id).bind(actor).fetch_optional(&mut *tx).await.map_err(internal)?.ok_or_else(missing)?;
        let encrypted: Option<(Vec<u8>, Uuid)> = sqlx::query_as(
            "SELECT secrets,grant_id FROM connection_oauth
             WHERE owner_id=$1 AND connection_id=$2 AND actor=$3
               AND ($4::text IS NULL OR status=$4) FOR UPDATE",
        )
        .bind(OWNER)
        .bind(id)
        .bind(actor)
        .bind(required_status)
        .fetch_optional(&mut *tx)
        .await
        .map_err(internal)?;
        Ok((
            tx,
            serde_json::from_value(body).map_err(internal)?,
            encrypted
                .map(|(b, grant_id)| self.open(id, actor, b).map(|s| (s, grant_id)))
                .transpose()?,
        ))
    }

    async fn complete(&self, query: Callback) -> Result<(), Status> {
        let actor = self.actor().await?;
        let hash = Sha256::digest(query.state).to_vec();
        let id: Uuid = sqlx::query_scalar(
            "SELECT connection_id FROM connection_oauth WHERE owner_id=$1 AND state_hash=$2 AND actor=$3",
        )
        .bind(OWNER)
        .bind(&hash)
        .bind(&actor)
        .fetch_optional(&self.db)
        .await
        .map_err(internal)?
        .ok_or_else(missing)?;
        let (mut tx, remote, secrets) = self.lock(id, &actor, Some("pending"), None).await?;
        let (mut secrets, _) = secrets.ok_or_else(missing)?;
        self.check_pin(
            id,
            &remote,
            Some(secrets.pending_client.as_ref().unwrap_or(&secrets.client)),
        )?;
        secrets.grant = None;
        let valid:bool=sqlx::query_scalar("SELECT expires_at>clock_timestamp() FROM connection_oauth WHERE owner_id=$1 AND connection_id=$2 AND state_hash=$3 AND status='pending' AND actor=$4")
            .bind(OWNER).bind(id).bind(hash).bind(&actor).fetch_optional(&mut *tx).await.map_err(internal)?.ok_or_else(missing)?;
        let verifier = secrets.verifier.take().ok_or_else(missing)?;
        let client = secrets.pending_client.take().unwrap_or_else(|| {
            let mut client = secrets.client.clone();
            client.scopes = remote.requested_scopes;
            client
        });
        let status = if !valid {
            "expired"
        } else if query.error.is_none()
            && client.callback == self.callback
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
        sqlx::query("UPDATE connection_oauth SET secrets=$3,state_hash=NULL,status=$4,grant_id=gen_random_uuid() WHERE owner_id=$1 AND connection_id=$2 AND actor=$5")
            .bind(OWNER).bind(id).bind(self.seal(id,&actor,&secrets)?).bind(status).bind(&actor).execute(&mut *tx).await.map_err(internal)?;
        tx.commit().await.map_err(internal)?;
        if status != "authorized" {
            return Err(Status::unauthenticated("Authorization failed"));
        }
        Ok(())
    }

    fn connection(
        &self,
        id: Uuid,
        actor: &str,
        body: serde_json::Value,
        encrypted: Option<Vec<u8>>,
    ) -> Result<Connection, Status> {
        let remote: Remote = serde_json::from_value(body).map_err(internal)?;
        let grant = encrypted
            .map(|b| self.open(id, actor, b))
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
                force_dcr: remote.force_dcr,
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
    LEFT JOIN connection_oauth o ON d.owner_id=o.owner_id AND d.id=o.connection_id AND o.actor=$2
        AND o.status='authorized'
    WHERE d.owner_id=$1 AND d.kind='connection' AND can_access(d.principal,d.acl,$2,'view')";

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
    let message = match service.complete(query).await {
        Ok(()) => "Authorized. You can close this tab.",
        Err(_) => "Authorization failed or expired. Return to MCP servers and try again.",
    };
    (
        [
            ("cache-control", "no-store"),
            ("referrer-policy", "no-referrer"),
        ],
        Html(format!(
            "<title>Artifacts</title><p>{message}</p><script>history.replaceState(null,'','/oauth/callback');window.close()</script>"
        )),
    ).into_response()
}

#[tonic::async_trait]
impl ConnectionService for Service {
    async fn list_connections(
        &self,
        req: Request<ListConnectionsRequest>,
    ) -> Result<Response<ListConnectionsResponse>, Status> {
        let actor = self.actor().await?;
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
            "{CONNECTIONS} AND ($3::uuid IS NULL OR d.id>$3) ORDER BY d.id LIMIT $4"
        ))
        .bind(OWNER)
        .bind(&actor)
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
            connections.push(self.connection(id, &actor, body, secrets)?);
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
        let actor = self.actor().await?;
        let id = req.into_inner().id;
        let connection = if id == "artifacts" {
            builtin()
        } else {
            let id = uuid(&id)?;
            access::allowed(&self.db, "connection", id, "view").await?;
            let (id, body, secrets) = sqlx::query_as(&format!("{CONNECTIONS} AND d.id=$3"))
                .bind(OWNER)
                .bind(&actor)
                .bind(id)
                .fetch_optional(&self.db)
                .await
                .map_err(internal)?
                .ok_or_else(missing)?;
            self.connection(id, &actor, body, secrets)?
        };
        Ok(Response::new(GetConnectionResponse {
            connection: Some(connection),
        }))
    }

    async fn start_o_auth(
        &self,
        req: Request<StartOAuthRequest>,
    ) -> Result<Response<StartOAuthResponse>, Status> {
        let actor = self.actor().await?;
        let id = uuid(&req.into_inner().connection_id)?;
        // Registration may be reused across flows, but never carry forward a token.
        let (mut tx, remote, existing) = self.lock(id, &actor, None, access::session()).await?;
        let existing = existing.map(|(s, _)| s.pending_client.unwrap_or(s.client));
        if remote.auth != "dcr" {
            return Err(Status::failed_precondition("Select OAuth first"));
        }
        self.check_pin(id, &remote, existing.as_ref())?;
        let client =
            Registration::register(&self.http, &remote, &self.callback, existing.as_ref()).await?;
        self.check_pin(id, &remote, Some(&client))?;
        let flow = Uuid::new_v4();
        let state = URL_SAFE_NO_PAD.encode(random::<32>()?);
        let verifier = URL_SAFE_NO_PAD.encode(random::<32>()?);
        let authorization_url = client.authorize(&state, &verifier)?;
        let secrets = Secrets {
            client: client.clone(),
            pending_client: Some(client),
            grant: None,
            verifier: Some(verifier),
        };
        let seconds = now() + 600;
        sqlx::query("INSERT INTO connection_oauth(owner_id,connection_id,secrets,flow_id,state_hash,expires_at,status,actor)
            VALUES ($1,$2,$3,$4,$5,to_timestamp($6),'pending',$7)
            ON CONFLICT (owner_id,connection_id,actor) DO UPDATE SET secrets=$3,flow_id=$4,state_hash=$5,
                expires_at=excluded.expires_at,status='pending',grant_id=excluded.grant_id")
            .bind(OWNER).bind(id).bind(self.seal(id,&actor,&secrets)?).bind(flow).bind(Sha256::digest(state).to_vec()).bind(seconds as f64).bind(&actor).execute(&mut *tx).await.map_err(internal)?;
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
        let status:String=sqlx::query_scalar("SELECT CASE WHEN status='pending' AND expires_at<=now() THEN 'expired' ELSE status END
            FROM connection_oauth o JOIN documents d ON d.owner_id=o.owner_id AND d.kind='connection' AND d.id=o.connection_id
            WHERE o.owner_id=$1 AND flow_id=$2 AND o.actor=$3 AND can_access(d.principal,d.acl,$3,'view')")
            .bind(OWNER).bind(flow).bind(self.actor().await?).fetch_optional(&self.db).await.map_err(internal)?.ok_or_else(missing)?;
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
        let actor = self.actor().await?;
        let id = uuid(&req.into_inner().connection_id)?;
        access::allowed(&self.db, "connection", id, "view").await?;
        let mut tx = self.db.begin().await.map_err(internal)?;
        sqlx::query(
            "SELECT id FROM documents WHERE owner_id=$1 AND kind='connection' AND id=$2 AND can_access(principal,acl,$3,'view') FOR UPDATE",
        )
        .bind(OWNER)
        .bind(id)
        .bind(&actor)
        .fetch_optional(&mut *tx)
        .await
        .map_err(internal)?.ok_or_else(missing)?;
        let retained = if self.pins.contains_key(&id) {
            let bytes:Option<Vec<u8>>=sqlx::query_scalar("SELECT secrets FROM connection_oauth WHERE owner_id=$1 AND connection_id=$2 AND actor=$3 FOR UPDATE")
                .bind(OWNER).bind(id).bind(&actor).fetch_optional(&mut *tx).await.map_err(internal)?;
            bytes
                .and_then(|b| self.open(id, &actor, b).ok())
                .map(|s| self.seal(id, &actor, &s.disconnected()))
                .transpose()?
        } else {
            None
        };
        if let Some(bytes) = retained {
            sqlx::query("UPDATE connection_oauth SET secrets=$4,grant_id=gen_random_uuid(),flow_id=NULL,state_hash=NULL,expires_at=NULL,status='expired' WHERE owner_id=$1 AND connection_id=$2 AND actor=$3")
                .bind(OWNER).bind(id).bind(&actor).bind(bytes).execute(&mut *tx).await.map_err(internal)?;
        } else {
            sqlx::query(
                "DELETE FROM connection_oauth WHERE owner_id=$1 AND connection_id=$2 AND actor=$3",
            )
            .bind(OWNER)
            .bind(id)
            .bind(&actor)
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
        }
        tx.commit().await.map_err(internal)?;
        Ok(Response::new(DisconnectOAuthResponse {}))
    }

    async fn test_connection(
        &self,
        req: Request<TestConnectionRequest>,
    ) -> Result<Response<TestConnectionResponse>, Status> {
        self.actor().await?;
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

#[derive(Clone)]
pub(crate) struct GrantLease {
    db: PgPool,
    id: Uuid,
    actor: String,
    endpoint: String,
    grant_id: Option<Uuid>,
}

impl GrantLease {
    // Changes with the person, the address and every new authorization.
    pub(crate) fn key(&self) -> (Uuid, String, String, Option<Uuid>) {
        (
            self.id,
            self.actor.clone(),
            self.endpoint.clone(),
            self.grant_id,
        )
    }

    // Streams can outlive the request's task-local actor.
    pub(crate) async fn check(&self) -> Result<(), Status> {
        let allowed: bool = sqlx::query_scalar(
            "SELECT EXISTS(
                SELECT FROM documents d WHERE d.owner_id=$1 AND d.kind='connection' AND d.id=$2
                AND can_access(d.principal,d.acl,$3,'view') AND d.body->>'endpoint'=$4
                AND ($3<>'default' OR EXISTS(SELECT FROM users WHERE id=$3 AND issuer=$6 AND subject=$7))
                AND (($5::uuid IS NULL AND d.body->>'auth'='none')
                  OR (d.body->>'auth'='dcr' AND EXISTS(
                    SELECT FROM connection_oauth WHERE owner_id=$1 AND connection_id=$2
                      AND actor=$3 AND grant_id=$5 AND status='authorized'))))",
        )
        .bind(OWNER)
        .bind(self.id)
        .bind(&self.actor)
        .bind(&self.endpoint)
        .bind(self.grant_id)
        .bind(env::var("OIDC_ISSUER").ok())
        .bind(env::var("ARTIFACTS_LEGACY_SUBJECT").ok().filter(|s| !s.is_empty()))
        .fetch_one(&self.db)
        .await
        .map_err(internal)?;
        if !allowed {
            return Err(Status::permission_denied("MCP connection access changed"));
        }
        Ok(())
    }
}

impl Service {
    pub(crate) async fn credentials(
        &self,
        id: &str,
    ) -> Result<(url::Url, Option<String>, GrantLease), Status> {
        let actor = self.actor().await?;
        let id = uuid(id)?;
        // Only a token refresh needs the row locks, which would make parallel calls wait in line.
        let (mut remote, mut secrets) = self.authorized(id, &actor).await?;
        let stale = secrets
            .as_ref()
            .and_then(|(s, _)| s.grant.as_ref())
            .is_some_and(Grant::expired);
        let mut refresh = None;
        if stale {
            let (tx, body, locked) = self.lock(id, &actor, Some("authorized"), None).await?;
            (remote, secrets, refresh) = (body, locked, Some(tx));
        }
        self.check_pin(id, &remote, secrets.as_ref().map(|(s, _)| &s.client))?;
        if crate::endpoints::GUEST.try_with(|_| ()).is_ok()
            && provider::url(&remote.endpoint)?
                .origin()
                .ascii_serialization()
                == crate::identity::origin()
        {
            return Err(Status::permission_denied(
                "Recursive endpoint delegation is disabled",
            ));
        }
        let (token, grant_id) = if remote.auth == "dcr" {
            let auth = || Status::unauthenticated("Authorize this server first");
            let (mut secrets, grant_id) = secrets.ok_or_else(auth)?;
            let grant = secrets.grant.as_ref().ok_or_else(auth)?;
            if let Some(tx) = refresh.as_mut().filter(|_| grant.expired()) {
                let refreshed = secrets
                    .client
                    .exchange(&self.http, None, grant.refresh.as_deref(), &grant.scopes)
                    .await;
                secrets.grant = match refreshed {
                    Ok(value) => Some(value),
                    Err(e) if e.code() == tonic::Code::Unauthenticated => None,
                    Err(e) => return Err(e),
                };
                let updated = sqlx::query(
                    "UPDATE connection_oauth SET secrets=$3,
                       status=CASE WHEN $5 THEN 'expired' ELSE status END,
                       grant_id=CASE WHEN $5 THEN gen_random_uuid() ELSE grant_id END
                     WHERE owner_id=$1 AND connection_id=$2 AND actor=$4
                       AND grant_id=$6 AND status='authorized'",
                )
                .bind(OWNER)
                .bind(id)
                .bind(self.seal(id, &actor, &secrets)?)
                .bind(&actor)
                .bind(secrets.grant.is_none())
                .bind(grant_id)
                .execute(&mut **tx)
                .await
                .map_err(internal)?;
                if updated.rows_affected() != 1 {
                    return Err(auth());
                }
                if secrets.grant.is_none() {
                    if let Some(tx) = refresh {
                        tx.commit().await.map_err(internal)?;
                    }
                    return Err(Status::unauthenticated("Grant expired. Authorize again."));
                }
            }
            (secrets.grant.map(|g| g.access), Some(grant_id))
        } else if remote.auth == "none" {
            (None, None)
        } else {
            return Err(Status::failed_precondition(
                "Unknown connection authentication",
            ));
        };
        if let Some(tx) = refresh {
            tx.commit().await.map_err(internal)?;
        }
        Ok((
            provider::url(&remote.endpoint)?,
            token,
            GrantLease {
                db: self.db.clone(),
                id,
                actor,
                endpoint: remote.endpoint,
                grant_id,
            },
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn service(db: PgPool) -> Service {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        Service {
            db,
            pins: Default::default(),
            key: Arc::new(LessSafeKey::new(
                UnboundKey::new(&AES_256_GCM, &[0; 32]).unwrap(),
            )),
            http: reqwest::Client::new(),
            mcp_http: reqwest::Client::new(),
            known: Default::default(),
            callback: "https://example.org/oauth/callback".into(),
        }
    }

    #[tokio::test]
    async fn pinned_disconnect_keeps_only_the_registration_and_rejects_replacement() {
        let mut service = service(PgPool::connect_lazy("postgres://localhost/artifacts").unwrap());
        let id = Uuid::new_v4();
        let remote = Remote {
            endpoint: "https://fixture.invalid/mcp".into(),
            auth: "dcr".into(),
            force_dcr: true,
            display_name: "test".into(),
            requested_scopes: vec![],
        };
        let mut secrets: Secrets = serde_json::from_value(serde_json::json!({
            "client":{"issuer":"iss","resource":"resource","callback":service.callback,
                      "client_id":"client","authorization":"auth","token":"token"},
            "grant":{"access":"private","scopes":[]},"verifier":"private"
        }))
        .unwrap();
        Arc::make_mut(&mut service.pins).insert(
            id,
            URL_SAFE_NO_PAD.encode(Sha256::digest("https://fixture.invalid/mcp\nclient")),
        );
        secrets.pending_client = Some(secrets.client.clone());
        let mut saved = secrets.disconnected();
        assert!(
            saved.grant.is_none() && saved.verifier.is_none() && saved.pending_client.is_none()
        );
        assert!(service.check_pin(id, &remote, Some(&saved.client)).is_ok());
        assert!(service.check_pin(id, &remote, None).is_err());
        saved.client.client_id = "other".into();
        assert!(service.check_pin(id, &remote, Some(&saved.client)).is_err());
        assert!(
            service
                .check_pin(Uuid::new_v4(), &remote, Some(&saved.client))
                .is_ok()
        );
    }

    #[tokio::test]
    async fn credentials_are_bound_to_actor_and_connection() {
        let service = service(PgPool::connect_lazy("postgres://localhost/artifacts").unwrap());
        assert!(service.actor().await.is_err());
        assert!(
            access::as_actor("public".into(), service.actor())
                .await
                .is_err()
        );
        let id = Uuid::new_v4();
        let secrets: Secrets = serde_json::from_value(serde_json::json!({
            "client":{"issuer":"iss","resource":"resource","callback":service.callback,
                      "client_id":"client","authorization":"auth","token":"token"},
            "grant":{"access":"private","scopes":[]}
        }))
        .unwrap();
        for actor in ["alice", "default"] {
            let sealed = service.seal(id, actor, &secrets).unwrap();
            assert!(service.open(id, "bob", sealed.clone()).is_err());
            assert!(service.open(Uuid::new_v4(), actor, sealed.clone()).is_err());
            assert_eq!(
                service
                    .open(id, actor, sealed)
                    .unwrap()
                    .grant
                    .unwrap()
                    .access,
                "private"
            );
        }
    }

    #[tokio::test]
    #[ignore = "requires a migrated disposable OAUTH_FIXTURE_DATABASE_URL"]
    async fn stale_tokens_do_not_survive_expiry_or_reauthorization() -> anyhow::Result<()> {
        let db = sqlx::postgres::PgPoolOptions::new()
            .max_connections(1)
            .connect(&env::var("OAUTH_FIXTURE_DATABASE_URL")?)
            .await?;
        let service = service(db.clone());
        let id = Uuid::new_v4();
        let secrets: Secrets = serde_json::from_value(serde_json::json!({
            "client":{"issuer":"iss","resource":"resource","callback":service.callback,
                      "client_id":"client","authorization":"auth","token":"token"},
            "grant":{"access":"stale","scopes":["read"]}
        }))?;
        sqlx::raw_sql("CREATE TEMP TABLE documents (LIKE public.documents INCLUDING DEFAULTS);
            CREATE TEMP TABLE connection_oauth (LIKE public.connection_oauth INCLUDING DEFAULTS INCLUDING GENERATED)")
            .execute(&db).await?;
        sqlx::query("INSERT INTO pg_temp.documents(owner_id,kind,id,principal,body) VALUES($1,'connection',$2,'alice',$3)")
            .bind(OWNER).bind(id).bind(serde_json::json!({"auth":"dcr","endpoint":"https://example.org/mcp",
                "displayName":"fixture","forceDcr":true,"requestedScopes":["read"]})).execute(&db).await?;
        sqlx::query(
            "INSERT INTO pg_temp.connection_oauth(owner_id,connection_id,actor,secrets,status)
                     VALUES($1,$2,'alice',$3,'authorized')",
        )
        .bind(OWNER)
        .bind(id)
        .bind(service.seal(id, "alice", &secrets)?)
        .execute(&db)
        .await?;
        access::as_actor("alice".into(), async {
            let id = id.to_string();
            let (_, _, lease) = service.credentials(&id).await?;
            lease.check().await?;
            for status in ["expired", "pending", "failed"] {
                sqlx::query("UPDATE pg_temp.connection_oauth SET status=$1")
                    .bind(status).execute(&db).await?;
                assert!(lease.check().await.is_err());
                assert!(matches!(service.credentials(&id).await, Err(s) if s.code()==tonic::Code::Unauthenticated));
                let response = service.get_connection(Request::new(GetConnectionRequest { id: id.clone() })).await?;
                let connection = response.into_inner().connection.unwrap();
                assert!(!connection.authorized && connection.granted_scopes.is_empty());
            }
            sqlx::query("UPDATE pg_temp.connection_oauth SET status='authorized',grant_id=gen_random_uuid()")
                .execute(&db).await?;
            assert!(lease.check().await.is_err());
            let mut pinned = service.clone();
            let connection=uuid(&id)?;
            Arc::make_mut(&mut pinned.pins).insert(connection, URL_SAFE_NO_PAD.encode(Sha256::digest("https://example.org/mcp\nclient")));
            let fresh=pinned.credentials(&id).await?.2;
            fresh.check().await?;
            pinned.disconnect_o_auth(Request::new(DisconnectOAuthRequest{connection_id:id.clone()})).await?;
            assert!(fresh.check().await.is_err());
            assert!(pinned.credentials(&id).await.is_err());
            let (tx, remote, existing)=pinned.lock(connection,"alice",Some("expired"),None).await?;
            let mut registration=existing.unwrap().0;
            tx.commit().await?;
            assert!(registration.grant.is_none());
            pinned.check_pin(connection,&remote,Some(&registration.client))?;
            registration.grant=secrets.grant;
            registration.client.client_id="replacement".into();
            sqlx::query("UPDATE pg_temp.connection_oauth SET status='authorized', secrets=$1")
                .bind(pinned.seal(connection,"alice",&registration)?).execute(&db).await?;
            assert!(pinned.credentials(&id).await.is_err());
            Ok(())
        }).await
    }
}
