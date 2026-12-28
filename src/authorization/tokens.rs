use axum::{
    Extension, Form, Json,
    extract::State,
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

use super::{Audience, Error, PROTECTED, Result, hash, identity, resource, scopes, secret};

#[derive(Deserialize)]
pub(super) struct Exchange {
    grant_type: String,
    client_id: String,
    resource: Option<String>,
    code: Option<String>,
    redirect_uri: Option<String>,
    code_verifier: Option<String>,
    refresh_token: Option<String>,
    scope: Option<String>,
}

const INVALID: Error = Error("invalid_grant");

fn challenge(verifier: &str) -> Result<String> {
    if !(43..=128).contains(&verifier.len())
        || !verifier
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-._~".contains(&b))
    {
        return Err(INVALID);
    }
    Ok(URL_SAFE_NO_PAD.encode(hash(verifier)))
}

impl Exchange {
    fn credential(&self) -> Result<&str> {
        if let Some(target) = &self.resource {
            Audience::parse(target)?;
        }
        match self.grant_type.as_str() {
            "authorization_code" if self.resource.is_none() => Err(Error("invalid_target")),
            "authorization_code" if self.refresh_token.is_none() => {
                self.code.as_deref().ok_or(INVALID)
            }
            "refresh_token" if self.code.is_none() => self.refresh_token.as_deref().ok_or(INVALID),
            "refresh_token" | "authorization_code" => Err(Error("invalid_request")),
            _ => Err(Error("unsupported_grant_type")),
        }
    }

    fn check(&self, target: &str, redirect: &str, pkce: &str, approved: &[String]) -> Result<()> {
        if self.resource.as_ref().is_some_and(|s| s != target)
            || !Audience::parse(target)?.permits(approved)
        {
            return Err(INVALID);
        }
        if self.grant_type == "authorization_code"
            && (self.redirect_uri.as_deref() != Some(redirect)
                || challenge(self.code_verifier.as_deref().ok_or(INVALID)?)? != pkce)
        {
            return Err(INVALID);
        }
        if let Some(value) = &self.scope {
            let requested = scopes(value)?;
            if requested.len() != approved.len() || requested.iter().any(|s| !approved.contains(s))
            {
                return Err(Error("invalid_scope"));
            }
        }
        Ok(())
    }
}

pub(super) async fn token(
    State(db): State<PgPool>,
    runtime: Option<Extension<super::Service>>,
    Form(form): Form<Exchange>,
) -> Result<Json<Value>> {
    let digest = hash(form.credential()?);
    let refresh = form.grant_type == "refresh_token";
    // An omitted refresh resource inherits the grant's audience. Lock the publication
    // before locking the grant, in the same order as artifact deletion.
    let candidate = sqlx::query_as::<_, (String, String)>(
        "SELECT resource,user_id FROM mcp_grants WHERE client_id=$1
         AND resource=COALESCE($2,resource) AND expires_at>now()
         AND (($3 AND refresh_hash=$4) OR (NOT $3 AND code_hash=$4))",
    )
    .bind(&form.client_id)
    .bind(&form.resource)
    .bind(refresh)
    .bind(&digest)
    .fetch_optional(&db)
    .await?;
    let (target, user) = candidate.unzip();
    let mut tx = if let (Some(target), Some(user)) = (&target, &user) {
        Audience::parse(target)?
            .begin_grant(&db, runtime, user)
            .await
            .map_err(|err| {
                if err.0 == "access_denied" {
                    INVALID
                } else {
                    err
                }
            })?
    } else {
        db.begin().await?
    };
    let grant = sqlx::query_as::<_, (Uuid, String, String, String, Vec<String>,bool)>(
        "SELECT g.id,resource,redirect_uri,challenge,scopes,allow_refresh FROM mcp_grants g JOIN users u ON u.id=g.user_id
         WHERE client_id=$1 AND resource=$2 AND expires_at>now() AND user_id=$7
           AND (($3 AND refresh_hash=$4) OR (NOT $3 AND code_hash=$4))
           AND NOT u.suspended AND u.issuer=$5 AND (u.id <> 'default' OR u.subject=$6) FOR UPDATE OF g",
    )
    .bind(&form.client_id)
    .bind(target)
    .bind(refresh)
    .bind(&digest)
    .bind(std::env::var("OIDC_ISSUER").ok())
    .bind(std::env::var("ARTIFACTS_LEGACY_SUBJECT").ok().filter(|s|!s.is_empty()))
    .bind(user)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((id, target, redirect, pkce, approved, allow_refresh)) = grant else {
        if refresh {
            // A second statement sees the winner of a concurrent rotation.
            revoke_matching(
                &mut tx,
                &form.client_id,
                form.resource.as_deref(),
                &digest,
                true,
            )
            .await?;
            tx.commit().await?;
        }
        return Err(INVALID);
    };
    form.check(&target, &redirect, &pkce, &approved)?;
    if refresh {
        sqlx::query("INSERT INTO mcp_spent_refresh (grant_id,digest) VALUES ($1,$2)")
            .bind(id)
            .bind(&digest)
            .execute(&mut *tx)
            .await?;
    }
    let access = secret();
    let next = allow_refresh.then(secret);
    let lifetime=sqlx::query_scalar::<_,i64>(
        "UPDATE mcp_grants SET access_hash=$2,refresh_hash=$3,code_hash=NULL,
        access_expires_at=now()+interval '1 hour',
        expires_at=CASE WHEN NOT allow_refresh THEN now()+interval '1 hour'
                        WHEN code_hash IS NULL THEN expires_at ELSE now()+interval '30 days' END
        WHERE id=$1 RETURNING floor(extract(epoch FROM least(expires_at,access_expires_at)-now()))::bigint",
    )
    .bind(id)
    .bind(hash(&access))
    .bind(next.as_deref().map(hash))
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    let mut response = json!({"access_token":access,"token_type":"Bearer",
        "expires_in":lifetime,"scope":approved.join(" ")});
    if let Some(next) = next {
        response["refresh_token"] = next.into();
    }
    Ok(Json(response))
}

#[derive(Deserialize)]
pub(super) struct Revocation {
    client_id: String,
    token: String,
    resource: Option<String>,
}

async fn revoke_matching(
    db: &mut sqlx::PgConnection,
    client: &str,
    target: Option<&str>,
    digest: &[u8],
    spent_only: bool,
) -> Result<()> {
    // Resolve the grant before waiting on a concurrent rotation. Its ID survives token changes.
    let grant = sqlx::query_as::<_, (Uuid, String)>(
        "SELECT id,resource FROM mcp_grants WHERE client_id=$1 AND resource=COALESCE($2,resource)
         AND ((NOT $4 AND (access_hash=$3 OR refresh_hash=$3))
          OR id=(SELECT grant_id FROM mcp_spent_refresh WHERE digest=$3))",
    )
    .bind(client)
    .bind(target)
    .bind(digest)
    .bind(spent_only)
    .fetch_optional(&mut *db)
    .await?;
    if let Some((id, target)) = grant
        && Audience::parse(&target).is_ok()
    {
        sqlx::query("DELETE FROM mcp_grants WHERE id=$1")
            .bind(id)
            .execute(db)
            .await?;
    }
    Ok(())
}

pub(super) async fn revoke(
    State(db): State<PgPool>,
    Form(form): Form<Revocation>,
) -> Result<StatusCode> {
    let mut tx = db.begin().await?;
    revoke_matching(
        &mut tx,
        &form.client_id,
        form.resource.as_deref(),
        &hash(&form.token),
        false,
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::OK)
}

fn unauthorized(audience: Audience) -> Response {
    let challenge = format!(
        "Bearer resource_metadata=\"{}{}\"",
        identity::origin(),
        audience.url(PROTECTED),
    );
    (
        StatusCode::UNAUTHORIZED,
        [(header::WWW_AUTHENTICATE, challenge)],
    )
        .into_response()
}

pub async fn bearer(
    db: &PgPool,
    headers: &HeaderMap,
) -> std::result::Result<(String, Vec<String>), Response> {
    authenticate(db, headers, Audience::Platform).await
}

pub async fn endpoint_bearer(
    db: &PgPool,
    headers: &HeaderMap,
    id: Uuid,
) -> std::result::Result<(String, Vec<String>), Response> {
    authenticate(db, headers, Audience::Endpoint(id)).await
}

async fn authenticate(
    db: &PgPool,
    headers: &HeaderMap,
    audience: Audience,
) -> std::result::Result<(String, Vec<String>), Response> {
    let mut auth = headers.get_all(header::AUTHORIZATION).iter();
    let Some((scheme, value)) = auth
        .next()
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.split_once(' '))
    else {
        return Err(unauthorized(audience));
    };
    if auth.next().is_some()
        || !scheme.eq_ignore_ascii_case("bearer")
        || value.len() != 43
        || !value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err(unauthorized(audience));
    }
    sqlx::query_as::<_, (String, Vec<String>)>(
        "SELECT user_id,scopes FROM mcp_grants g JOIN users u ON u.id=g.user_id
         WHERE resource=$1 AND access_hash=$2 AND access_expires_at>now() AND expires_at>now()
           AND NOT u.suspended AND u.issuer=$3 AND (u.id <> 'default' OR u.subject=$4)",
    )
    .bind(audience.url(&resource()))
    .bind(hash(value))
    .bind(std::env::var("OIDC_ISSUER").ok())
    .bind(
        std::env::var("ARTIFACTS_LEGACY_SUBJECT")
            .ok()
            .filter(|s| !s.is_empty()),
    )
    .fetch_optional(db)
    .await
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE.into_response())?
    .filter(|(_, scopes)| audience.permits(scopes))
    .ok_or_else(|| unauthorized(audience))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    #[ignore = "requires OIDC_ISSUER, fixture OAUTH_KEY_PATH and a migrated disposable AUTHORIZATION_FIXTURE_DATABASE_URL"]
    async fn rotation_isolation_and_revocation() -> anyhow::Result<()> {
        let db = PgPool::connect(&std::env::var("AUTHORIZATION_FIXTURE_DATABASE_URL")?).await?;
        let user = secret();
        sqlx::query("INSERT INTO users(id,issuer,subject,name) VALUES ($1,$2,$1,'Test')")
            .bind(&user)
            .bind(std::env::var("OIDC_ISSUER")?)
            .execute(&db)
            .await?;
        let client = secret();
        let verifier = secret();
        let cb = "http://localhost/cb";
        let id = Uuid::new_v4();
        let runtime = super::super::flow::publication(&db, &user, id).await?;
        let exchange = |id: &str,
                        target: Option<String>,
                        code: Option<String>,
                        refresh_token: Option<String>| {
            token(
                State(db.clone()),
                Some(Extension(runtime.clone())),
                Form(Exchange {
                    grant_type: if code.is_some() {
                        "authorization_code"
                    } else {
                        "refresh_token"
                    }
                    .into(),
                    client_id: id.into(),
                    resource: target,
                    code,
                    refresh_token,
                    scope: None,
                    code_verifier: Some(verifier.clone()),
                    redirect_uri: Some(cb.into()),
                }),
            )
        };
        let auth = |v: &Value| {
            let mut headers = HeaderMap::new();
            headers.insert(
                header::AUTHORIZATION,
                format!("Bearer {}", v["access_token"].as_str().unwrap())
                    .parse()
                    .unwrap(),
            );
            headers
        };
        let endpoint = Audience::Endpoint(id);
        let other = Audience::Endpoint(Uuid::new_v4());
        for (audience, scope, replay) in [
            (Audience::Platform, "stores:read", true),
            (Audience::Platform, "stores:read", false),
            (endpoint, "endpoint:read", true),
            (endpoint, "endpoint:call", false),
        ] {
            let target = Some(audience.url(&resource()));
            let code = secret();
            let grant = Uuid::new_v4();
            sqlx::query("INSERT INTO mcp_grants
                (id,user_id,client_id,redirect_uri,resource,scopes,challenge,allow_refresh,code_hash,expires_at)
                VALUES ($1,$2,$3,$4,$5,ARRAY[$8::text],$6,true,$7,now()+interval '1 minute')")
                .bind(grant).bind(&user).bind(&client).bind(cb).bind(&target)
                .bind(challenge(&verifier).unwrap()).bind(hash(&code)).bind(scope).execute(&db).await?;
            assert!(
                exchange("other", target.clone(), Some(code.clone()), None)
                    .await
                    .is_err()
            );
            for wrong in [Audience::Platform, endpoint, other]
                .into_iter()
                .filter(|a| *a != audience)
            {
                assert!(
                    exchange(
                        &client,
                        Some(wrong.url(&resource())),
                        Some(code.clone()),
                        None
                    )
                    .await
                    .is_err()
                );
            }
            if audience == endpoint {
                sqlx::query("UPDATE builds SET version=2 WHERE artifact_id=$1")
                    .bind(id)
                    .execute(&db)
                    .await?;
                assert!(
                    exchange(&client, target.clone(), Some(code.clone()), None)
                        .await
                        .is_err()
                );
                sqlx::query("UPDATE builds SET version=1 WHERE artifact_id=$1")
                    .bind(id)
                    .execute(&db)
                    .await?;
            }
            let Json(first) = exchange(&client, target.clone(), Some(code.clone()), None)
                .await
                .unwrap();
            assert!(
                exchange(&client, target.clone(), Some(code), None)
                    .await
                    .is_err()
            );
            assert_eq!(
                authenticate(&db, &auth(&first), audience).await.unwrap(),
                (user.clone(), vec![scope.into()])
            );
            let refresh = first["refresh_token"].as_str().unwrap().to_owned();
            for wrong in [Audience::Platform, endpoint, other]
                .into_iter()
                .filter(|a| *a != audience)
            {
                assert_eq!(
                    authenticate(&db, &auth(&first), wrong)
                        .await
                        .unwrap_err()
                        .status(),
                    StatusCode::UNAUTHORIZED
                );
                let wrong_target = Some(wrong.url(&resource()));
                assert!(
                    exchange(&client, wrong_target.clone(), None, Some(refresh.clone()))
                        .await
                        .is_err()
                );
                revoke(
                    State(db.clone()),
                    Form(Revocation {
                        client_id: client.clone(),
                        token: refresh.clone(),
                        resource: wrong_target,
                    }),
                )
                .await
                .unwrap();
            }
            assert!(
                exchange("other", target.clone(), None, Some(refresh.clone()))
                    .await
                    .is_err()
            );
            if replay {
                sqlx::query("UPDATE mcp_grants SET access_expires_at=now() WHERE id=$1")
                    .bind(grant)
                    .execute(&db)
                    .await?;
                assert_eq!(
                    authenticate(&db, &auth(&first), audience)
                        .await
                        .unwrap_err()
                        .status(),
                    StatusCode::UNAUTHORIZED
                );
            }
            if audience == endpoint {
                sqlx::query("UPDATE builds SET endpoint_abi=NULL WHERE artifact_id=$1")
                    .bind(id)
                    .execute(&db)
                    .await?;
                assert!(
                    exchange(&client, None, None, Some(refresh.clone()))
                        .await
                        .is_err()
                );
                sqlx::query("UPDATE builds SET endpoint_abi=1 WHERE artifact_id=$1")
                    .bind(id)
                    .execute(&db)
                    .await?;
            }
            let Json(next) = exchange(&client, None, None, Some(refresh.clone()))
                .await
                .unwrap();
            assert!(authenticate(&db, &auth(&first), audience).await.is_err());
            assert!(
                exchange(
                    &client,
                    Some(other.url(&resource())),
                    None,
                    Some(refresh.clone())
                )
                .await
                .is_err()
            );
            assert!(authenticate(&db, &auth(&next), audience).await.is_ok());
            if replay {
                assert!(
                    exchange(&client, target.clone(), None, Some(refresh))
                        .await
                        .is_err()
                );
            } else {
                revoke(
                    State(db.clone()),
                    Form(Revocation {
                        client_id: client.clone(),
                        token: next["access_token"].as_str().unwrap().into(),
                        resource: None,
                    }),
                )
                .await
                .unwrap();
            }
            assert!(authenticate(&db, &auth(&next), audience).await.is_err());
            assert!(
                exchange(
                    &client,
                    target,
                    None,
                    Some(next["refresh_token"].as_str().unwrap().into())
                )
                .await
                .is_err()
            );
        }
        sqlx::query("DELETE FROM users WHERE id=$1")
            .bind(user)
            .execute(&db)
            .await?;
        Ok(())
    }

    #[test]
    fn pkce_exact_callback_and_grant_binding() {
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let pkce = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";
        let cb = "https://client/cb";
        let mut request = Exchange {
            grant_type: "authorization_code".into(),
            client_id: "one".into(),
            code: Some("code".into()),
            resource: Some(resource()),
            code_verifier: Some(verifier.into()),
            redirect_uri: Some(cb.into()),
            refresh_token: None,
            scope: None,
        };
        let approved = ["stores:read".into()];
        let endpoint = format!("{}/{}", resource(), Uuid::new_v4());
        assert!(request.check(&resource(), cb, pkce, &approved).is_ok());
        assert!(
            request
                .check(&resource(), "https://client/cb/", pkce, &approved)
                .is_err()
        );
        assert!(request.check(&resource(), cb, "wrong", &approved).is_err());
        assert!(request.check(&resource(), cb, pkce, &[]).is_err());
        assert!(
            request
                .check(&endpoint, cb, pkce, &["endpoint:read".into()])
                .is_err()
        );
        request.resource = Some("other".into());
        assert!(request.credential().is_err());
        request.resource = None;
        assert!(request.credential().is_err());
        request.grant_type = "refresh_token".into();
        assert!(request.credential().is_err());
        request.code = None;
        request.refresh_token = Some("refresh".into());
        assert_eq!(request.credential().unwrap(), "refresh");
        assert!(request.check(&endpoint, cb, pkce, &approved).is_err());
        assert!(
            request
                .check(&endpoint, cb, pkce, &["endpoint:read".into()])
                .is_ok()
        );
        request.resource = Some(format!("{}/{}", resource(), Uuid::new_v4()));
        assert!(
            request
                .check(&endpoint, cb, pkce, &["endpoint:read".into()])
                .is_err()
        );
        request.resource = None;
        request.scope = Some("stores:write".into());
        assert!(request.check(&resource(), cb, pkce, &approved).is_err());
    }
}
