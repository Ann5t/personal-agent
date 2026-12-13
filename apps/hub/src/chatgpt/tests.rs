//! Only loopback servers are used. The fixture generates a new RSA signing
//! key per test with the same Node runtime used to build the client.
use super::*;
use axum::{
    Json, Router,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD as B64},
};
use ring::{
    rand::SystemRandom,
    signature::{RSA_PKCS1_SHA256, RsaKeyPair},
};
use sha2::{Digest, Sha256};
use std::{
    process::Command,
    sync::{Arc, Mutex as Lock},
};
use tempfile::tempdir;
use url::Url;

type Fields = HashMap<String, String>;

#[test]
fn only_documented_parameters_reach_the_browser() -> Result<()> {
    let host = "urn:uuid:81f6c015-ee88-43fb-97a5-dd55908cb101";
    for (client, consent) in [
        (None, false),
        (Some("oaiapp_test"), false),
        (Some("oaiapp_test"), true),
    ] {
        let attempt = Attempt::new(1455, None, None, client.map(str::to_owned))?;
        let clean = attempt.authorize(host, consent)?;
        let url = Url::parse(&clean)?;
        let fields: Fields = url.query_pairs().into_owned().collect();
        assert_eq!(
            fields.len(),
            if client.is_none() || consent { 11 } else { 10 }
        );
        assert!(!fields.contains_key("originator"));
        assert_eq!(fields.contains_key("agent_name_hint"), client.is_none());
        assert_eq!(fields.contains_key("prompt"), consent);
        let normalize = |raw: &str| oauth::browser_url(raw, 1455, &attempt.state);
        assert_eq!(normalize(&clean)?, clean);
        // Unknown extensions from a paired host cannot change the public request
        // or smuggle login hints, credentials or a verifier into the browser.
        let extra = format!(
            "{clean}&originator=personal_agent&code_verifier=private&login_hint=ignored&other=ignore"
        );
        assert_eq!(normalize(&extra)?, clean);
        for invalid in [
            format!("{clean}&state={}", attempt.state),
            format!("{clean}&redirect_uri=extra"),
            format!("{clean}#fragment"),
            clean.replace("auth.openai.com", "example.invalid"),
            clean.replace("auth.openai.com", "user@auth.openai.com"),
            clean.replace("127.0.0.1", "localhost"),
            clean.replace("S256", "plain"),
            clean.replace("code_challenge=", "absent="),
            clean.replace(&attempt.state, "other"),
        ] {
            assert!(normalize(&invalid).is_err());
        }
        assert!(oauth::browser_url(&clean, 1456, &attempt.state).is_err());
    }
    Ok(())
}

#[tokio::test]
async fn network_check_only_reports_confirmed_region_denials() -> Result<()> {
    let router = Router::new()
        .route(
            "/.well-known/jwks.json",
            get(|headers: HeaderMap| async move {
                assert!(!headers.contains_key("authorization"));
                (
                    StatusCode::FORBIDDEN,
                    Json(json!({"error":{
                        "code":"unsupported_country_region_territory", "message":"private-context"
                    }})),
                )
            }),
        )
        .route(
            "/v1/models",
            get(|headers: HeaderMap| async move {
                assert!(!headers.contains_key("authorization"));
                (
                    StatusCode::FORBIDDEN,
                    "private-context unsupported_country_region_territory",
                )
            }),
        );
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
    let api = OpenAI::fixture(format!("http://{}", listener.local_addr()?));
    let server = tokio::spawn(async move { axum::serve(listener, router).await });
    let check = api.check().await;
    server.abort();
    assert_eq!(
        check["auth"],
        "OpenAI 不支持主服务所在的访问地区（HTTP 403）"
    );
    assert_eq!(check["models"], "访问被拒绝（HTTP 403）");
    assert!(!check.to_string().contains("private-context"));
    Ok(())
}

struct Mock {
    key: RsaKeyPair,
    jwks: Value,
    begin: Lock<Fields>,
    calls: Lock<Vec<String>>,
    release: tokio::sync::Notify,
    fail_catalog: Lock<bool>,
}
impl Mock {
    fn new() -> Self {
        let pair=Command::new("node").args(["-e",r#"
          const c=require('node:crypto')
          const {privateKey,publicKey}=c.generateKeyPairSync('rsa',{modulusLength:2048})
          console.log(JSON.stringify({pub:publicKey.export({format:'jwk'}),key:privateKey.export({format:'der',type:'pkcs8'}).toString('base64')}))
        "#]).output().expect("Node.js test runtime");
        assert!(pair.status.success());
        let pair: Value = serde_json::from_slice(&pair.stdout).unwrap();
        let key = RsaKeyPair::from_pkcs8(&STANDARD.decode(pair["key"].as_str().unwrap()).unwrap())
            .unwrap();
        let mut public = pair["pub"].clone();
        public["kid"] = json!("ephemeral");
        Self {
            key,
            jwks: json!({"keys":[public]}),
            begin: Lock::default(),
            calls: Lock::default(),
            release: Default::default(),
            fail_catalog: Lock::default(),
        }
    }
    fn sign(&self, payload: Value) -> String {
        let msg = format!(
            "{}.{}",
            B64.encode(br#"{"alg":"RS256","kid":"ephemeral"}"#),
            B64.encode(payload.to_string())
        );
        let mut signature = vec![0; self.key.public().modulus_len()];
        self.key
            .sign(
                &RSA_PKCS1_SHA256,
                &SystemRandom::new(),
                msg.as_bytes(),
                &mut signature,
            )
            .unwrap();
        format!("{msg}.{}", B64.encode(signature))
    }
}

fn claims(nonce: &str) -> Value {
    json!({"iss":AUTH,"sub":"person-1","aud":"oaiapp_test","nonce":nonce,"iat":now()-10,"exp":now()+600,"email":"hidden@example.invalid"})
}

#[test]
fn identity_checks_signature_nonce_audience_and_time() {
    let mock = Mock::new();
    let jwt = mock.sign(claims("first"));
    let check = |s: &str| identity::validate(s, &mock.jwks, "oaiapp_test", Some("first")).is_ok();
    assert!(check(&jwt));
    assert!(!check(&format!("{jwt}AA")));
    for (field, bad) in [
        ("exp", json!(now() - 1)),
        ("nonce", json!("different")),
        ("iss", json!("https://example.invalid")),
        ("aud", json!("other")),
        ("azp", json!("other")),
        ("sub", json!("")),
    ] {
        let mut c = claims("first");
        c[field] = bad;
        assert!(!check(&mock.sign(c)));
    }
}

async fn tokens(State(mock): State<Arc<Mock>>, headers: HeaderMap, body: String) -> Response {
    assert!(!headers.contains_key("originator"));
    let v: Fields = url::form_urlencoded::parse(body.as_bytes())
        .into_owned()
        .collect();
    assert!(!v.contains_key("client_secret"));
    assert_eq!(v["client_id"], "oaiapp_test");
    assert_eq!(v["resource"], CHATGPT_API);
    mock.calls.lock().unwrap().push(v["grant_type"].clone());
    if v["grant_type"] == "refresh_token" {
        assert_eq!(v["refresh_token"], "rotation-one");
        assert!(!v.contains_key("scope"));
        return Json(
            json!({"access_token":"new-access","refresh_token":"rotation-two","token_type":"Bearer","expires_in":3600}),
        ).into_response();
    }
    if v["code"] == "token-denied" {
        return (
            StatusCode::FORBIDDEN,
            "<html>do-not-forward-user-data</html>",
        )
            .into_response();
    }
    if v["code"] == "region-denied" {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({"error":{"code":"unsupported_country_region_territory","message":"do-not-forward-user-data"}})),
        ).into_response();
    }
    if v["code"] == "wrong-scope" {
        mock.release.notified().await;
    }
    let begin = mock.begin.lock().unwrap();
    assert_eq!(begin["redirect_uri"], v["redirect_uri"]);
    assert_eq!(
        begin["code_challenge"],
        B64.encode(Sha256::digest(v["code_verifier"].as_bytes()))
    );
    let mut c = claims(&begin["nonce"]);
    if v["code"] == "wrong-account" {
        c["sub"] = json!("other-person")
    }
    if v["code"] == "wrong-scope" {
        return Json(json!({"id_token":mock.sign(c),"scope":"openid email"})).into_response();
    }
    let catalog_error = v["code"] == "catalog-denied";
    *mock.fail_catalog.lock().unwrap() = catalog_error;
    let grant = if catalog_error {
        "openid email offline_access chatgpt.tokens.use.direct"
    } else {
        &begin["scope"]
    };
    Json(
        json!({"access_token":"initial-access","refresh_token":"rotation-one","token_type":"bearer",
        "id_token":mock.sign(c),"expires_in":if catalog_error {3600} else {30},"scope":grant}),
    )
    .into_response()
}

async fn list(State(mock): State<Arc<Mock>>, headers: HeaderMap) -> Response {
    assert!(!headers.contains_key("originator"));
    if !headers.contains_key("authorization") {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error":{"message":"do-not-forward-user-data"}})),
        )
            .into_response();
    }
    assert_eq!(headers["authorization"], "Bearer initial-access");
    if std::mem::take(&mut *mock.fail_catalog.lock().unwrap()) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({"error":{"code":"unrecognized","message":"do-not-forward-user-data"}})),
        )
            .into_response();
    }
    Json(json!({"models":[
        {"visibility":"hidden","slug":"invisible","display_name":"Hidden"},
        {"visibility":"list","slug":"second","display_name":"Model B","supported_reasoning_levels":[{"effort":"low"},{"effort":"high"}],"input_modalities":["text","image"]},
        {"visibility":"list","slug":"first","display_name":"Model A","supports_web_search":false}
    ]})).into_response()
}

async fn revoke(State(mock): State<Arc<Mock>>, body: String) {
    let v: Fields = url::form_urlencoded::parse(body.as_bytes())
        .into_owned()
        .collect();
    assert_eq!(v["token"], "rotation-two");
    assert_eq!(v["token_type_hint"], "refresh_token");
    mock.calls.lock().unwrap().push("revoke".into())
}

async fn pair(master: &Arc<App>, phone: &Arc<App>) -> String {
    master
        .devices(
            serde_json::from_value(json!({"op":"host","name":"测试主机","ip":"127.0.0.1"}))
                .unwrap(),
        )
        .await
        .unwrap();
    let result = master
        .devices(serde_json::from_value(json!({"op":"issue_code"})).unwrap())
        .await
        .unwrap();
    phone
        .devices(
            serde_json::from_value(json!({"op":"join","code":result["code"],"name":"客户端"}))
                .unwrap(),
        )
        .await
        .unwrap();
    let joined = phone
        .devices(serde_json::from_value(json!({"op":"poll"})).unwrap())
        .await
        .unwrap();
    joined["active"]["id"].as_str().unwrap().into()
}

#[tokio::test]
async fn full_loopback_pair_exchange_refresh_logout() -> Result<()> {
    let mock = Arc::new(Mock::new());
    let router = Router::new()
        .route("/api/accounts/oauth/token", post(tokens))
        .route("/api/accounts/oauth/revoke", post(revoke))
        .route("/v1/models", get(list))
        .route(
            "/.well-known/jwks.json",
            get(
                |State(m): State<Arc<Mock>>, headers: HeaderMap| async move {
                    assert!(!headers.contains_key("authorization"));
                    Json(m.jwks.clone())
                },
            ),
        )
        .with_state(mock.clone());
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
    let base = format!("http://{}", listener.local_addr()?);
    let fixture = tokio::spawn(async move { axum::serve(listener, router).await });
    let dir = tempdir()?;
    let other = tempdir()?;
    let mut owner = App::open(dir.path(), None)?;
    Arc::get_mut(&mut owner.plan).unwrap().api = OpenAI::fixture(base);
    let phone = App::open(other.path(), None)?;
    let master = owner.clone().start(0).await?;
    let client = phone.clone().start(0).await?;
    let host_ref = Arc::new(owner.clone());
    let phone_ref = Arc::new(phone.clone());
    let scope = pair(&host_ref, &phone_ref).await;
    let (origin, key) = client.url.split_once('#').unwrap();
    let http = reqwest::Client::builder().no_proxy().build()?;
    let call = |input: Value| {
        http.post(format!("{origin}api"))
            .bearer_auth(key)
            .header("x-workspace", &scope)
            .json(&input)
    };
    let login = |id: Option<&str>| call(json!({"op":"chatgpt_login","id":id})).send();
    let check: Value = call(json!({"op":"chatgpt","input":{"action":"check"}}))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    assert!(check["auth"].as_str().unwrap().contains("签名公钥"));
    assert!(check["models"].as_str().unwrap().contains("401"));
    assert!(!check.to_string().contains("do-not-forward"));
    let stale: Value = login(None).await?.error_for_status()?.json().await?;
    phone_ref
        .devices(serde_json::from_value(
            json!({"op":"switch","remote":false}),
        )?)
        .await?;
    let wrong = http
        .get(format!("{origin}auth/callback"))
        .query(&[
            ("state", stale["attempt"].as_str().unwrap()),
            ("client_id", "oaiapp_test"),
            ("code", "not-to-be-used"),
        ])
        .send()
        .await?;
    assert!(wrong.text().await?.contains("没有完成"));
    assert!(mock.calls.lock().unwrap().is_empty());
    phone_ref
        .devices(serde_json::from_value(
            json!({"op":"switch","remote":true}),
        )?)
        .await?;
    let mut chosen = None::<String>;
    for code in [
        "token-denied",
        "region-denied",
        "wrong-scope",
        "catalog-denied",
        "success",
        "wrong-account",
    ] {
        let start: Value = login(chosen.as_deref())
            .await?
            .error_for_status()?
            .json()
            .await?;
        let url = Url::parse(start["url"].as_str().unwrap())?;
        let q: Fields = url.query_pairs().into_owned().collect();
        assert_eq!(q["redirect_uri"], format!("{origin}auth/callback"));
        assert_eq!(q["ext_agent_host_id"], owner.db.chatgpt_host()?);
        assert_ne!(q["ext_agent_host_id"], phone.db.chatgpt_host()?);
        assert_eq!(q["code_challenge_method"], "S256");
        assert!(!q.contains_key("originator"));
        assert_eq!(
            q.get("prompt").map(String::as_str),
            (code == "catalog-denied").then_some("consent")
        );
        assert_eq!(start["needs_consent"], code == "catalog-denied");
        assert!(
            q["scope"]
                .split_ascii_whitespace()
                .any(|s| s == "chatgpt.tokens.use.direct")
        );
        let mut callback = Url::parse(&q["redirect_uri"])?;
        callback
            .query_pairs_mut()
            .append_pair("state", &q["state"])
            .append_pair("code", code);
        if chosen.is_some() {
            assert!(!q.contains_key("agent_name_hint"));
            assert_eq!(q["client_id"], "oaiapp_test");
        } else {
            assert_eq!(q["client_id"], oauth::NEW);
            assert_eq!(q["agent_name_hint"], "Personal Agent");
            callback
                .query_pairs_mut()
                .append_pair("client_id", "oaiapp_test");
        }
        *mock.begin.lock().unwrap() = q;
        let bad = http
            .get(format!("{origin}auth/callback?state=bad&code=bad"))
            .send()
            .await?;
        assert!(bad.text().await?.contains("没有完成"));
        let reply = http
            .get(callback.clone())
            .timeout(std::time::Duration::from_secs(4))
            .send()
            .await?;
        assert_eq!(reply.headers()["cache-control"], "no-store");
        assert_eq!(reply.headers()["referrer-policy"], "no-referrer");
        assert_eq!(reply.url().path(), "/auth/received");
        assert!(reply.url().query().is_none());
        let refresh = http.get(reply.url().clone()).send().await?;
        assert!(refresh.text().await?.contains("已收到登录结果"));
        let html = reply.text().await?;
        assert!(html.contains("已收到登录结果"));
        assert!(!html.contains(code) && !html.contains("oaiapp_test"));
        let poll = || call(json!({"op":"chatgpt_status","attempt":start["attempt"]})).send();
        if code == "wrong-scope" {
            assert_eq!(poll().await?.json::<Value>().await?["status"], "verifying");
            mock.release.notify_one();
        }
        let status: Value = tokio::time::timeout(std::time::Duration::from_secs(8), async {
            loop {
                let state: Value = poll().await?.error_for_status()?.json().await?;
                if state["status"] != "verifying" {
                    return Ok::<_, anyhow::Error>(state);
                }
                tokio::time::sleep(std::time::Duration::from_millis(15)).await;
            }
        })
        .await??;
        assert!(!status.to_string().contains("do-not-forward"));
        assert!(!status.to_string().contains("initial-access"));
        if code == "success" {
            assert_eq!(status["status"], "success");
            let info: Value = call(json!({"op":"overview"})).send().await?.json().await?;
            for raw in ["initial-access", "rotation-one", "hidden@", "invisible"] {
                assert!(!info.to_string().contains(raw))
            }
            assert_eq!(info["services"][0]["models"][0]["id"], "second");
            assert_eq!(
                info["services"][0]["models"][0]["effort"],
                json!(["low", "high"])
            );
            assert_eq!(info["services"][0]["models"][0]["images"], true);
            assert_eq!(info["services"][0]["models"][1]["native_search"], false);
            assert!(phone.db.overview()?.services.is_empty());
            chosen = info["services"][0]["id"].as_str().map(String::from);
        } else if code == "wrong-scope" {
            assert_eq!(status["status"], "needs_consent", "{status}");
            chosen = status["id"].as_str().map(String::from);
            let info = owner.db.overview()?;
            assert!(info.services[0].models.is_empty());
            assert!(info.defaults.service.is_empty());
            assert!(
                owner
                    .model_key(&info.services[0])
                    .await
                    .unwrap_err()
                    .contains("尚未授权")
            );
            assert!(!owner.account(chosen.as_ref().unwrap())?.1.active());
        } else if code == "catalog-denied" {
            assert_eq!(status["status"], "needs_models", "{status}");
            assert_eq!(status["id"], chosen.as_deref().unwrap());
            assert!(
                status["message"]
                    .as_str()
                    .unwrap()
                    .contains("读取模型被拒绝（HTTP 403）")
            );
            assert!(owner.db.overview()?.services[0].models.is_empty());
            assert!(owner.account(chosen.as_ref().unwrap())?.1.active());
            let before = mock.calls.lock().unwrap().len();
            call(json!({"op":"chatgpt","input":{"action":"models","id":chosen}}))
                .send()
                .await?
                .error_for_status()?;
            assert_eq!(mock.calls.lock().unwrap().len(), before);
            let info = owner.db.overview()?;
            assert_eq!(info.services[0].models.len(), 2);
            assert_eq!(info.defaults.model, "second");
        } else {
            assert_eq!(status["status"], "error");
            if code == "token-denied" {
                assert!(
                    status["message"]
                        .as_str()
                        .unwrap()
                        .contains("交换授权被拒绝（HTTP 403）")
                );
                assert!(owner.db.overview()?.services.is_empty());
            } else if code == "region-denied" {
                assert_eq!(
                    status["message"],
                    "授权请求被拒绝（HTTP 403）。OpenAI 不支持主服务所在的访问地区。"
                );
                assert!(owner.db.overview()?.services.is_empty());
            }
        }
        assert!(
            http.get(callback)
                .send()
                .await?
                .text()
                .await?
                .contains("没有完成")
        );
    }
    let info = owner.db.overview()?;
    assert_eq!(info.services.len(), 1);
    let s = &info.services[0];
    assert!(owner.db.credential(s).is_err());
    for entry in std::fs::read_dir(dir.path())? {
        let entry = entry?;
        // Windows takes exclusive byte-range locks on active.lock and
        // SQLite's shared memory file. Check both actual data stores.
        if !matches!(
            entry.file_name().to_str(),
            Some("assistant.sqlite3" | "assistant.sqlite3-wal")
        ) {
            continue;
        }
        let raw = std::fs::read(entry.path())?;
        for secret in ["rotation-one", "initial-access", "hidden@example.invalid"] {
            assert!(
                !raw.windows(secret.len())
                    .any(|span| span == secret.as_bytes())
            );
        }
    }
    let (a, b) = tokio::join!(owner.model_key(s), owner.model_key(s));
    assert_eq!(a.unwrap().as_str(), "new-access");
    assert_eq!(b.unwrap().as_str(), "new-access");
    let logout: Value = call(json!({"op":"chatgpt","input":{"action":"logout","id":chosen}}))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    assert_eq!(logout["revoked"], true);
    assert!(owner.db.overview()?.services.is_empty());
    assert_eq!(
        *mock.calls.lock().unwrap(),
        [
            "authorization_code",
            "authorization_code",
            "authorization_code",
            "authorization_code",
            "authorization_code",
            "authorization_code",
            "refresh_token",
            "revoke"
        ]
    );
    fixture.abort();
    master.server.abort();
    client.server.abort();
    Ok(())
}
