use axum::{
    Form, Json,
    extract::State,
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

use super::{Error, PROTECTED, Result, hash, identity, resource, scopes, secret};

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
    fn credential(&self, audience: &str) -> Result<&str> {
        if self.resource.as_ref().is_some_and(|s| s != audience) {
            return Err(Error("invalid_target"));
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

    fn check(&self, redirect: &str, pkce: &str, approved: &[String]) -> Result<()> {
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
    Form(form): Form<Exchange>,
) -> Result<Json<Value>> {
    let audience = resource();
    let digest = hash(form.credential(&audience)?);
    let refresh = form.grant_type == "refresh_token";
    let mut tx = db.begin().await?;
    let grant = sqlx::query_as::<_, (Uuid, String, String, Vec<String>,bool)>(
        "SELECT g.id,redirect_uri,challenge,scopes,allow_refresh FROM mcp_grants g JOIN users u ON u.id=g.user_id
         WHERE client_id=$1 AND resource=$2 AND expires_at>now()
           AND (($3 AND refresh_hash=$4) OR (NOT $3 AND code_hash=$4))
           AND NOT u.suspended AND u.issuer=$5 AND (u.id <> 'default' OR u.subject=$6) FOR UPDATE OF g",
    )
    .bind(&form.client_id)
    .bind(&audience)
    .bind(refresh)
    .bind(&digest)
    .bind(std::env::var("OIDC_ISSUER").ok())
    .bind(std::env::var("ARTIFACTS_LEGACY_SUBJECT").ok().filter(|s|!s.is_empty()))
    .fetch_optional(&mut *tx)
    .await?;
    let Some((id, redirect, pkce, approved, allow_refresh)) = grant else {
        if refresh {
            // A second statement sees the winner of a concurrent rotation.
            sqlx::query(
                "DELETE FROM mcp_grants WHERE client_id=$1 AND resource=$2
                AND id=(SELECT grant_id FROM mcp_spent_refresh WHERE digest=$3)",
            )
            .bind(&form.client_id)
            .bind(&audience)
            .bind(&digest)
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
        }
        return Err(INVALID);
    };
    form.check(&redirect, &pkce, &approved)?;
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
}

pub(super) async fn revoke(
    State(db): State<PgPool>,
    Form(form): Form<Revocation>,
) -> Result<StatusCode> {
    sqlx::query("DELETE FROM mcp_grants WHERE client_id=$1 AND resource=$2 AND
        (access_hash=$3 OR refresh_hash=$3 OR id=(SELECT grant_id FROM mcp_spent_refresh WHERE digest=$3))")
        .bind(form.client_id).bind(resource()).bind(hash(&form.token)).execute(&db).await?;
    Ok(StatusCode::OK)
}

fn unauthorized() -> Response {
    let challenge = format!(
        "Bearer resource_metadata=\"{}{PROTECTED}\"",
        identity::origin()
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
    let mut auth = headers.get_all(header::AUTHORIZATION).iter();
    let Some((scheme, value)) = auth
        .next()
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.split_once(' '))
    else {
        return Err(unauthorized());
    };
    if auth.next().is_some() || !scheme.eq_ignore_ascii_case("bearer") || value.len() != 43 {
        return Err(unauthorized());
    }
    sqlx::query_as(
        "SELECT user_id,scopes FROM mcp_grants g JOIN users u ON u.id=g.user_id
         WHERE resource=$1 AND access_hash=$2 AND access_expires_at>now() AND expires_at>now()
           AND NOT u.suspended AND u.issuer=$3 AND (u.id <> 'default' OR u.subject=$4)",
    )
    .bind(resource())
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
    .ok_or_else(unauthorized)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    #[ignore = "requires OIDC_ISSUER and a migrated disposable AUTHORIZATION_FIXTURE_DATABASE_URL"]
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
        let exchange = |id: &str, code: Option<String>, refresh_token: Option<String>| {
            token(
                State(db.clone()),
                Form(Exchange {
                    grant_type: if code.is_some() {
                        "authorization_code"
                    } else {
                        "refresh_token"
                    }
                    .into(),
                    client_id: id.into(),
                    resource: Some(resource()),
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
        for replay in [true, false] {
            let code = secret();
            sqlx::query("INSERT INTO mcp_grants
                (id,user_id,client_id,redirect_uri,resource,scopes,challenge,allow_refresh,code_hash,expires_at)
                VALUES ($1,$2,$3,$4,$5,ARRAY['stores:read'],$6,true,$7,now()+interval '1 minute')")
                .bind(Uuid::new_v4()).bind(&user).bind(&client).bind(cb).bind(resource())
                .bind(challenge(&verifier).unwrap()).bind(hash(&code)).execute(&db).await?;
            assert!(exchange("other", Some(code.clone()), None).await.is_err());
            let Json(first) = exchange(&client, Some(code.clone()), None).await.unwrap();
            assert!(exchange(&client, Some(code), None).await.is_err());
            assert_eq!(
                bearer(&db, &auth(&first)).await.unwrap(),
                (user.clone(), vec!["stores:read".into()])
            );
            let refresh = first["refresh_token"].as_str().unwrap().to_owned();
            assert!(
                exchange("other", None, Some(refresh.clone()))
                    .await
                    .is_err()
            );
            let Json(next) = exchange(&client, None, Some(refresh.clone()))
                .await
                .unwrap();
            assert!(bearer(&db, &auth(&first)).await.is_err());
            assert!(bearer(&db, &auth(&next)).await.is_ok());
            if replay {
                assert!(exchange(&client, None, Some(refresh)).await.is_err());
            } else {
                revoke(
                    State(db.clone()),
                    Form(Revocation {
                        client_id: client.clone(),
                        token: next["access_token"].as_str().unwrap().into(),
                    }),
                )
                .await
                .unwrap();
            }
            assert!(bearer(&db, &auth(&next)).await.is_err());
            assert!(
                exchange(
                    &client,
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
            resource: Some("target".into()),
            code_verifier: Some(verifier.into()),
            redirect_uri: Some(cb.into()),
            refresh_token: None,
            scope: None,
        };
        assert!(request.check(cb, pkce, &[]).is_ok());
        assert!(request.check("https://client/cb/", pkce, &[]).is_err());
        assert!(request.check(cb, "wrong", &[]).is_err());
        assert!(request.credential("other").is_err());
        request.resource = None;
        assert!(request.credential("target").is_err());
        request.grant_type = "refresh_token".into();
        assert!(request.credential("target").is_err());
        request.code = None;
        request.refresh_token = Some("refresh".into());
        assert_eq!(request.credential("target").unwrap(), "refresh");
        request.scope = Some("stores:write".into());
        assert!(request.check(cb, pkce, &["stores:read".into()]).is_err());
    }
}
