//! Two independent services, with separate databases and loopback interfaces.
use agent_hub::{App, Running};
use reqwest::{Client, StatusCode};
use serde_json::{Value, json};
use tempfile::{TempDir, tempdir};

struct Device {
    dir: TempDir,
    process: Running,
    http: Client,
    scope: String,
}
impl Device {
    async fn open() -> Self {
        let dir = tempdir().unwrap();
        let process = App::open(dir.path(), None).unwrap().start(0).await.unwrap();
        Self {
            dir,
            process,
            http: Client::builder().no_proxy().build().unwrap(),
            scope: String::new(),
        }
    }
    async fn call(&self, path: &str, body: Value) -> (StatusCode, Value) {
        let (base, key) = self.process.url.split_once('#').unwrap();
        let resp = self
            .http
            .post(format!("{base}{path}"))
            .bearer_auth(key)
            .header("x-workspace", &self.scope)
            .json(&body)
            .send()
            .await
            .unwrap();
        (resp.status(), resp.json().await.unwrap())
    }
    async fn devices(&self, body: Value) -> Value {
        let (code, value) = self.call("api/devices", body).await;
        assert!(
            code.is_success(),
            "device management failed: {}",
            value["error"]
        );
        value
    }
    async fn data(&self, body: Value) -> Value {
        let (code, value) = self.call("api", body).await;
        assert!(code.is_success(), "command failed: {}", value["error"]);
        value
    }
    async fn host(&self) {
        self.devices(json!({"op":"host","name":"书房电脑","ip":"127.0.0.1"}))
            .await;
    }
    async fn invite(&self) -> Value {
        self.devices(json!({"op":"invite"})).await["code"].clone()
    }
    async fn connect(&mut self, host: &Self) {
        let code = host.invite().await;
        let joined = self
            .devices(json!({"op":"join","code":code,"name":"随身设备"}))
            .await;
        let status = host.devices(json!({"op":"status"})).await;
        let pending = &status["host"]["pending"];
        assert_eq!(pending["digits"], joined["waiting"]["digits"]);
        assert_eq!(pending["digits"].as_str().unwrap().len(), 6);
        assert_eq!(pending["device"]["name"], "随身设备");
        assert!(self.devices(json!({"op":"poll"})).await["active"].is_null());
        host.devices(json!({"op":"approve","id":pending["device"]["id"],"allow":true}))
            .await;
        let status = self.devices(json!({"op":"poll"})).await;
        self.scope = status["active"]["id"].as_str().unwrap().to_string();
        assert_eq!(status["active"]["name"], "书房电脑");
    }
}

#[tokio::test]
async fn approval_scopes_drafts_and_revocation() {
    let host = Device::open().await;
    let mut client = Device::open().await;
    host.data(json!({"op":"configure","input":{"service":{"name":"模拟服务","api":"chat","endpoint":"https://example.invalid/v1","models":[{"id":"alpha"}]},"key":"demo-key-hidden-from-peer"}})).await;
    let p = host
        .data(json!({"op":"create","title":"共享阅读","kind":"project"}))
        .await;
    let local = client
        .data(json!({"op":"create","title":"只在手机","kind":"project"}))
        .await;
    host.host().await;
    client.connect(&host).await;
    let response = client.data(json!({"op":"overview"})).await;
    assert_eq!(response["spaces"][0]["id"], p["id"]);
    assert!(!response.to_string().contains("demo-key-hidden-from-peer"));
    let origin = host.data(json!({"op":"overview"})).await;
    let q = client
        .data(json!({"op":"create","title":"手机创建","kind":"project"}))
        .await;
    assert_eq!(
        host.data(json!({"op":"thread","id":q["id"]})).await["space"]["title"],
        "手机创建"
    );
    assert!(
        host.data(json!({"op":"overview"})).await["revision"].as_i64()
            > origin["revision"].as_i64()
    );
    for (dev, phrase) in [(&host, "电脑上写到一半"), (&client, "手机上写到一半")] {
        dev.data(json!({"op":"save_draft","space":p["id"],"draft":{"request":agent_protocol::new_id(),"text":phrase}})).await;
    }
    for (dev, phrase) in [(&host, "电脑上写到一半"), (&client, "手机上写到一半")] {
        assert_eq!(
            dev.data(json!({"op":"draft","space":p["id"]})).await["text"],
            phrase
        );
    }
    assert!(
        !client
            .call(
                "api",
                json!({"op":"remove_service","id":response["services"][0]["id"]})
            )
            .await
            .0
            .is_success()
    );
    let peers = host.devices(json!({"op":"status"})).await;
    host.devices(json!({"op":"remove","id":peers["host"]["peers"][0]["device"]["id"]}))
        .await;
    let (status, error) = client.call("api", json!({"op":"overview"})).await;
    assert!(!status.is_success());
    assert!(error["error"].as_str().unwrap().contains("移除"), "{error}");
    client.devices(json!({"op":"switch","remote":false})).await;
    // No old tab may write a message to the wrong workspace after switching.
    assert!(
        !client
            .call(
                "api",
                json!({"op":"create","title":"过期的请求","kind":"project"})
            )
            .await
            .0
            .is_success()
    );
    client.scope.clear();
    let restored = client.data(json!({"op":"overview"})).await;
    assert_eq!(restored["spaces"].as_array().unwrap().len(), 1);
    assert_eq!(restored["spaces"][0]["id"], local["id"]);
    assert!(
        !std::fs::read(client.dir.path().join("assistant.sqlite3"))
            .unwrap()
            .windows(25)
            .any(|w| w == b"demo-key-hidden-from-peer")
    );
    host.devices(json!({"op":"shutdown"})).await;
}

#[tokio::test]
async fn rejected_or_consumed_invitations_grant_no_access() {
    let host = Device::open().await;
    let a = Device::open().await;
    let b = Device::open().await;
    host.host().await;
    let first = host.invite().await;
    host.devices(json!({"op":"cancel_invite"})).await;
    let request = |code: Value| json!({"op":"join","code":code,"name":"手机"});
    assert!(!a.call("api/devices", request(first)).await.0.is_success());
    let active = host.invite().await;
    let state = a.devices(request(active.clone())).await;
    assert!(!b.call("api/devices", request(active)).await.0.is_success());
    assert!(state["active"].is_null());
    let s = host.devices(json!({"op":"status"})).await;
    host.devices(json!({"op":"approve","id":s["host"]["pending"]["device"]["id"],"allow":false}))
        .await;
    let (status, _) = a.call("api/devices", json!({"op":"poll"})).await;
    assert!(!status.is_success());
    let info = host.devices(json!({"op":"status"})).await;
    assert_eq!(info["host"]["peers"], json!([]));
    assert!(a.devices(json!({"op":"status"})).await["active"].is_null());
    host.devices(json!({"op":"shutdown"})).await;
}
