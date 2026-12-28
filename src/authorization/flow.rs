use super::*;

pub(super) async fn publication(db: &PgPool, user: &str, id: Uuid) -> anyhow::Result<Service> {
    std::env::var("OAUTH_KEY_PATH")?;
    let storage = crate::Storage {
        db: db.clone(),
        changes: tokio::sync::broadcast::channel(8).0,
        blobs: std::sync::Arc::new(object_store::memory::InMemory::new()),
    };
    let mut versions = vec![];
    for external in [true, false] {
        let manifest = json!({"abi":1,"external":external,"events":[{"name":"ready"}]}).to_string();
        let hash = format!("{:x}", Sha256::digest(manifest.as_bytes()));
        storage
            .blobs
            .put(&format!("{}/{hash}", crate::OWNER).into(), manifest.into())
            .await?;
        versions.push(json!({"files":[{"path":"artifact.json","data":{"sha256":hash}}]}));
    }
    sqlx::query(
        "INSERT INTO documents(owner_id,kind,id,body,principal) VALUES ($1,'artifact',$2,$3,$4)",
    )
    .bind(crate::OWNER)
    .bind(id)
    .bind(json!({"versions":versions}))
    .bind(user)
    .execute(db)
    .await?;
    let build: Uuid = sqlx::query_scalar(
        "INSERT INTO builds(artifact_id,version,shell_id,digest,status,actor,endpoint_abi)
        VALUES ($1,1,'solid','demo','succeeded',$2,1) RETURNING id",
    )
    .bind(id)
    .bind(user)
    .fetch_one(db)
    .await?;
    sqlx::query("INSERT INTO promotions(artifact_id,active) VALUES ($1,$2)")
        .bind(id)
        .bind(build)
        .execute(db)
        .await?;
    Ok(Service(storage, crate::oauth::Service::new(db.clone())?))
}

#[tokio::test]
#[ignore = "requires OIDC_ISSUER, fixture OAUTH_KEY_PATH and a migrated disposable AUTHORIZATION_FIXTURE_DATABASE_URL"]
async fn endpoint_consent_and_browser_revocation() -> anyhow::Result<()> {
    let db = PgPool::connect(&std::env::var("AUTHORIZATION_FIXTURE_DATABASE_URL")?).await?;
    let user = secret();
    let session = secret();
    sqlx::query("INSERT INTO users(id,issuer,subject,name) VALUES ($1,$2,$1,'Test')")
        .bind(&user)
        .bind(std::env::var("OIDC_ISSUER")?)
        .execute(&db)
        .await?;
    sqlx::query(
        "INSERT INTO browser_sessions(token_hash,user_id,origin,expires_at)
        VALUES ($1,$2,$3,now()+interval '1 hour')",
    )
    .bind(hash(&session))
    .bind(&user)
    .bind(identity::origin())
    .execute(&db)
    .await?;

    let id = Uuid::new_v4();
    let runtime = publication(&db, &user, id).await?;
    let app = routes(db.clone()).layer(Extension(runtime));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let base = format!("http://{}", listener.local_addr()?);
    let server = tokio::spawn(async move { axum::serve(listener, app).await });
    let origin = identity::origin();
    let host = origin.split_once("://").unwrap().1;
    let prefix = if origin.starts_with("https:") {
        "__Host-"
    } else {
        ""
    };
    let cookie = format!("{prefix}artifacts-session={session}");
    let http = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let browser = |request: reqwest::RequestBuilder| {
        request
            .header(header::HOST, host)
            .header(header::COOKIE, &cookie)
            .header(header::ORIGIN, &origin)
    };
    let metadata = http
        .get(format!("{base}{PROTECTED}/{id}"))
        .send()
        .await?
        .error_for_status()?
        .json::<Value>()
        .await?;
    let target = metadata["resource"].as_str().unwrap();
    assert_eq!(target, format!("{}/{id}", resource()));

    let cb = "http://127.0.0.1/cb";
    let scope = "endpoint:read";
    let registration = http
        .post(format!("{base}/oauth/register"))
        .json(&json!({"redirect_uris":[cb],"scope":scope}))
        .send()
        .await?
        .error_for_status()?
        .json::<Value>()
        .await?;
    let client = registration["client_id"].as_str().unwrap();
    let verifier = secret();
    let authorize = |scope: &str| {
        let mut url = Url::parse(&format!("{base}/oauth/authorize")).unwrap();
        url.query_pairs_mut().extend_pairs([
            ("client_id", client),
            ("redirect_uri", cb),
            ("resource", target),
            ("scope", scope),
            ("response_type", "code"),
            ("code_challenge_method", "S256"),
            ("code_challenge", &URL_SAFE_NO_PAD.encode(hash(&verifier))),
        ]);
        browser(http.get(url)).send()
    };
    assert_eq!(
        authorize("endpoint:call").await?.status(),
        StatusCode::BAD_REQUEST
    );
    sqlx::query("UPDATE builds SET actor='another-principal' WHERE artifact_id=$1")
        .bind(id)
        .execute(&db)
        .await?;
    assert_eq!(authorize(scope).await?.status(), StatusCode::BAD_REQUEST);
    sqlx::query("UPDATE builds SET actor=$2,version=2 WHERE artifact_id=$1")
        .bind(id)
        .bind(&user)
        .execute(&db)
        .await?;
    assert_eq!(authorize(scope).await?.status(), StatusCode::BAD_REQUEST);
    sqlx::query("UPDATE builds SET version=1 WHERE artifact_id=$1")
        .bind(id)
        .execute(&db)
        .await?;
    let page = authorize(scope).await?.error_for_status()?.text().await?;
    assert!(page.contains(target) && page.contains(scope));
    let nonce = page
        .split_once("name=\"nonce\" value=\"")
        .unwrap()
        .1
        .split('"')
        .next()
        .unwrap();
    let allow = |resource: &str| {
        browser(http.post(format!("{base}/oauth/authorize")))
            .form(&[
                ("decision", "allow"),
                ("nonce", nonce),
                ("resource", resource),
            ])
            .send()
    };
    assert_eq!(allow(&resource()).await?.status(), StatusCode::BAD_REQUEST);
    sqlx::query("UPDATE promotions SET active=NULL WHERE artifact_id=$1")
        .bind(id)
        .execute(&db)
        .await?;
    assert_eq!(allow(target).await?.status(), StatusCode::BAD_REQUEST);
    sqlx::query("UPDATE promotions SET active=(SELECT id FROM builds WHERE artifact_id=$1) WHERE artifact_id=$1")
        .bind(id).execute(&db).await?;
    let redirect = allow(target).await?;
    assert_eq!(redirect.status(), StatusCode::SEE_OTHER);
    assert_eq!(allow(target).await?.status(), StatusCode::BAD_REQUEST);
    let location = Url::parse(redirect.headers()[header::LOCATION].to_str()?)?;
    let code = location.query_pairs().find(|(k, _)| k == "code").unwrap().1;
    let token = http
        .post(format!("{base}/oauth/token"))
        .form(&[
            ("grant_type", "authorization_code"),
            ("client_id", client),
            ("code", &code),
            ("redirect_uri", cb),
            ("code_verifier", &verifier),
            ("resource", target),
        ])
        .send()
        .await?
        .error_for_status()?
        .json::<Value>()
        .await?;
    let mut headers = HeaderMap::new();
    headers.insert(
        header::AUTHORIZATION,
        format!("Bearer {}", token["access_token"].as_str().unwrap()).parse()?,
    );
    assert_eq!(
        endpoint_bearer(&db, &headers, id).await.unwrap(),
        (user.clone(), vec![scope.into()])
    );
    assert_eq!(
        bearer(&db, &headers).await.unwrap_err().status(),
        StatusCode::UNAUTHORIZED
    );

    let page = browser(http.get(format!("{base}/oauth/grants")))
        .send()
        .await?
        .error_for_status()?
        .text()
        .await?;
    assert!(page.contains(target) && page.contains(client));
    let grant = page
        .split_once("name=\"id\" value=\"")
        .unwrap()
        .1
        .split('"')
        .next()
        .unwrap();
    let disconnect = |resource: &str| {
        browser(http.post(format!("{base}/oauth/grants")))
            .form(&[("id", grant), ("resource", resource)])
            .send()
    };
    assert_eq!(
        disconnect(&resource()).await?.status(),
        StatusCode::SEE_OTHER
    );
    assert!(endpoint_bearer(&db, &headers, id).await.is_ok());
    assert_eq!(disconnect(target).await?.status(), StatusCode::SEE_OTHER);
    assert_eq!(
        endpoint_bearer(&db, &headers, id)
            .await
            .unwrap_err()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    server.abort();
    let other = format!("{}/{}", resource(), Uuid::new_v4());
    for audience in [
        resource(),
        other.clone(),
        target.into(),
        format!("https://old.test/mcp/{id}"),
    ] {
        sqlx::query("INSERT INTO mcp_grants(id,user_id,client_id,redirect_uri,resource,scopes,challenge,allow_refresh,consent_hash,expires_at)
            VALUES (gen_random_uuid(),$1,$2,$3,$4,'{endpoint:read}','',false,$5,now()+interval '1 hour')")
            .bind(&user).bind(client).bind(cb).bind(audience).bind(hash(&secret())).execute(&db).await?;
    }
    sqlx::query("DELETE FROM promotions WHERE artifact_id=$1")
        .bind(id)
        .execute(&db)
        .await?;
    sqlx::query("DELETE FROM builds WHERE artifact_id=$1")
        .bind(id)
        .execute(&db)
        .await?;
    sqlx::query("DELETE FROM documents WHERE kind='artifact' AND id=$1")
        .bind(id)
        .execute(&db)
        .await?;
    let remaining: Vec<String> =
        sqlx::query_scalar("SELECT resource FROM mcp_grants WHERE user_id=$1 ORDER BY resource")
            .bind(&user)
            .fetch_all(&db)
            .await?;
    assert_eq!(remaining, [resource(), other]);
    let reuse = sqlx::query("INSERT INTO documents(owner_id,kind,id,body,principal) VALUES ($1,'artifact',$2,'{}','other-owner')")
        .bind(crate::OWNER).bind(id).execute(&db).await.unwrap_err();
    assert_eq!(
        reuse.as_database_error().unwrap().constraint(),
        Some("artifact_identities_pkey")
    );
    sqlx::query("DELETE FROM users WHERE id=$1")
        .bind(user)
        .execute(&db)
        .await?;
    sqlx::query("DELETE FROM mcp_clients WHERE client_id=$1")
        .bind(client)
        .execute(&db)
        .await?;
    Ok(())
}
