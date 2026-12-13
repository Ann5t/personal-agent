//! Only loopback servers are used. The fixture generates a new RSA signing
//! key per test with the same Node runtime used to build the client.
use super::*;
use axum::{
    Json, Router,
    extract::State,
    http::HeaderMap,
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
struct Mock {
    key: RsaKeyPair,
    jwks: Value,
    begin: Lock<Fields>,
    calls: Lock<Vec<String>>,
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

async fn tokens(State(mock): State<Arc<Mock>>, body: String) -> Json<Value> {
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
        );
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
    let grant = if v["code"] == "wrong-scope" {
        "openid email"
    } else {
        &begin["scope"]
    };
    Json(
        json!({"access_token":"initial-access","refresh_token":"rotation-one","token_type":"bearer",
        "id_token":mock.sign(c),"expires_in":30,"scope":grant}),
    )
}

async fn list(headers: HeaderMap) -> Json<Value> {
    assert_eq!(headers["authorization"], "Bearer initial-access");
    Json(json!({"models":[
        {"visibility":"hidden","slug":"invisible","display_name":"Hidden"},
        {"visibility":"list","slug":"second","display_name":"Model B","supported_reasoning_levels":[{"effort":"low"},{"effort":"high"}],"input_modalities":["text","image"]},
        {"visibility":"list","slug":"first","display_name":"Model A","supports_web_search":false}
    ]}))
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
        .devices(serde_json::from_value(json!({"op":"issue_code","manager":true})).unwrap())
        .await
        .unwrap();
    phone
        .devices(
            serde_json::from_value(json!({"op":"join","code":result["code"],"name":"管理端"}))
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
            get(|State(m): State<Arc<Mock>>| async move { Json(m.jwks.clone()) }),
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
    for code in ["wrong-scope", "success", "wrong-account"] {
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
        let reply = http.get(callback.clone()).send().await?;
        assert_eq!(reply.headers()["cache-control"], "no-store");
        let html = reply.text().await?;
        let status: Value = call(json!({"op":"chatgpt_status","attempt":start["attempt"]}))
            .send()
            .await?
            .json()
            .await?;
        if code == "success" {
            assert!(html.contains("已连接"), "{status}");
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
        } else {
            assert_eq!(status["status"], "error");
            assert!(html.contains("没有完成"));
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
            "refresh_token",
            "revoke"
        ]
    );
    fixture.abort();
    master.server.abort();
    client.server.abort();
    Ok(())
}
