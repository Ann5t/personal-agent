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
async fn busy_port_and_stale_address_keep_the_old_server_and_paired_phone() {
    let host = Device::open().await;
    let mut phone = Device::open().await;
    host.host().await;
    phone.connect(&host).await;
    let before = host.devices(json!({"op":"status"})).await;
    let ip = before["host"]["address"].as_str().unwrap();
    let occupied = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let target = occupied.local_addr().unwrap().to_string();
    for (endpoint, replacing) in [(&target[..], ip), (ip, "127.0.0.1:1024")] {
        let (status,_)=host.call("api/devices",json!({"op":"host","name":"新地址","ip":"127.0.0.1","endpoint":endpoint,"replacing":replacing})).await;
        assert!(!status.is_success());
        let state = host.devices(json!({"op":"status"})).await;
        assert_eq!(state["host"]["address"], ip);
        assert_eq!(state["host"]["enabled"], true);
        assert_eq!(
            state["host"]["peers"][0]["device"],
            before["host"]["peers"][0]["device"]
        );
        assert!(!phone.data(json!({"op":"overview"})).await["linked"].is_null());
    }
    host.devices(
        json!({"op":"host","name":"原地址改名","ip":"127.0.0.1","endpoint":ip,"replacing":ip}),
    )
    .await;
    assert!(!phone.data(json!({"op":"overview"})).await["linked"].is_null());
    host.devices(json!({"op":"shutdown"})).await;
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
    client
        .data(json!({"op":"remove_service","id":response["services"][0]["id"]}))
        .await;
    assert_eq!(
        host.data(json!({"op":"overview"})).await["services"],
        json!([])
    );
    let peers = host.devices(json!({"op":"status"})).await;
    host.devices(json!({"op":"remove","id":peers["host"]["peers"][0]["device"]["id"]}))
        .await;
    let (status, error) = client.call("api", json!({"op":"overview"})).await;
    assert!(!status.is_success());
    assert!(error["error"].as_str().unwrap().contains("移除"), "{error}");
    assert_eq!(error["revoked"], true);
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
    let old = client.devices(json!({"op":"current"})).await["pairing"].clone();
    client.devices(json!({"op":"forget","pairing":old})).await;
    client.connect(&host).await;
    let (status, error) = client
        .call("api/devices", json!({"op":"forget","pairing":old}))
        .await;
    assert!(!status.is_success());
    assert_eq!(error["revoked"], false);
    assert_eq!(
        client.data(json!({"op":"overview"})).await["linked"]["id"],
        client.scope
    );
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

async fn join_with_code(client: &mut Device, host: &Device) {
    let issued = host.devices(json!({"op":"issue_code"})).await;
    let snap = client
        .devices(json!({"op":"join","code":issued["code"],"name":"新设备"}))
        .await;
    assert!(snap["waiting"]["preapproved"] == true);
    let h = host.devices(json!({"op":"status"})).await;
    assert!(h["host"]["pending"].is_null());
    assert_eq!(h["host"]["code_id"], issued["id"]);
    let joined = client.devices(json!({"op":"poll"})).await;
    client.scope = joined["active"]["id"].as_str().unwrap().to_owned();
    let view = client.data(json!({"op":"overview"})).await;
    assert_eq!(view["linked"]["id"], client.scope);
    assert!(view["linked"].get("manager").is_none());
    assert!(host.devices(json!({"op":"status"})).await["host"]["code_id"].is_null());
}

#[tokio::test]
async fn paired_devices_share_settings_without_sharing_raw_credentials() {
    let host = Device::open().await;
    let mut phone = Device::open().await;
    let mut desktop = Device::open().await;
    host.host().await;
    join_with_code(&mut phone, &host).await;
    let configure = json!({"op":"configure","input":{"service":{"name":"自己的模型","api":"chat","endpoint":"https://example.invalid/v1","models":[{"id":"model-id"}]},"key":"private-setting-must-stay-on-host"}});
    let saved = phone.data(configure.clone()).await;
    assert!(
        !saved
            .to_string()
            .contains("private-setting-must-stay-on-host")
    );
    join_with_code(&mut desktop, &host).await;
    let login = desktop.data(json!({"op":"chatgpt_login"})).await;
    assert!(
        login["url"]
            .as_str()
            .unwrap()
            .starts_with("https://auth.openai.com/")
    );
    let pending = json!({"op":"chatgpt_status","attempt":login["attempt"]});
    assert_eq!(desktop.data(pending.clone()).await["status"], "waiting");
    assert!(!phone.call("api", pending.clone()).await.0.is_success());
    desktop
        .data(json!({"op":"chatgpt_cancel","attempt":login["attempt"]}))
        .await;
    assert!(!desktop.call("api", pending).await.0.is_success());
    assert!(
        !desktop
            .call(
                "api",
                json!({"op":"chatgpt","input":{"action":"models","id":"anything"}})
            )
            .await
            .0
            .is_success()
    );
    let info = desktop.data(json!({"op":"overview"})).await;
    assert_eq!(info["services"][0]["name"], "自己的模型");
    assert!(
        !info
            .to_string()
            .contains("private-setting-must-stay-on-host")
    );
    let source = desktop.data(json!({"op":"configure","input":{"service":{"name":"电脑的搜索","api":"searxng","endpoint":"https://example.invalid/search","models":[]},"key":""}})).await;
    let settings = phone.data(json!({"op":"overview"})).await;
    assert_eq!(settings["services"].as_array().unwrap().len(), 2);
    let mut defaults = settings["defaults"].clone();
    defaults["web"] = json!("multiple");
    defaults["sources"] = json!([source["id"]]);
    desktop
        .data(json!({"op":"defaults","choice":defaults}))
        .await;
    assert_eq!(
        phone.data(json!({"op":"overview"})).await["defaults"]["sources"][0],
        source["id"]
    );
    desktop
        .data(json!({"op":"remove_service","id":source["id"]}))
        .await;
    assert_eq!(
        host.data(json!({"op":"overview"})).await["services"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let status = host.devices(json!({"op":"status"})).await;
    let peers = status["host"]["peers"].as_array().unwrap();
    assert_eq!(peers.len(), 2);
    assert!(peers.iter().all(|p| p.get("manager").is_none()));
    host.devices(json!({"op":"remove","id":peers[0]["device"]["id"]}))
        .await;
    assert!(!phone.call("api", configure).await.0.is_success());
    assert!(
        desktop
            .call("api", json!({"op":"overview"}))
            .await
            .0
            .is_success()
    );
    host.devices(json!({"op":"shutdown"})).await;
}

#[tokio::test]
async fn single_use_code_supports_revocation_and_cannot_be_replayed() {
    let host = Device::open().await;
    let a = Device::open().await;
    let b = Device::open().await;
    host.host().await;
    let make = || host.devices(json!({"op":"issue_code"}));
    let old = make().await;
    let new = make().await;
    host.devices(json!({"op":"cancel_code","id":old["id"]}))
        .await;
    let join = |t: &Value| json!({"op":"join","name":"设备","code":t["code"]});
    assert!(!a.call("api/devices", join(&old)).await.0.is_success());
    let (a1, b1) = tokio::join!(
        a.call("api/devices", join(&new)),
        b.call("api/devices", join(&new))
    );
    assert_ne!(a1.0.is_success(), b1.0.is_success());
    let (winner, loser) = if a1.0.is_success() {
        (&a, &b)
    } else {
        (&b, &a)
    };
    assert!(winner.devices(json!({"op":"poll"})).await["active"].is_object());
    assert!(!loser.call("api/devices", join(&new)).await.0.is_success());
    let next = make().await;
    let snap = loser.devices(join(&next)).await;
    assert!(snap["waiting"]["preapproved"] == true);
    host.devices(json!({"op":"cancel_code","id":next["id"]}))
        .await;
    assert!(
        !loser
            .call("api/devices", json!({"op":"poll"}))
            .await
            .0
            .is_success()
    );
    let status = host.devices(json!({"op":"status"})).await;
    assert_eq!(status["host"]["peers"].as_array().unwrap().len(), 1);
    host.devices(json!({"op":"shutdown"})).await;
}

#[tokio::test]
async fn explicit_ports_do_not_enable_wildcard_listeners_or_unconfirmed_internet_contact() {
    let host = Device::open().await;
    for (ip, endpoint) in [
        ("0.0.0.0", "10.2.3.4:18443"),
        ("127.0.0.1", "10.2.3.4:18443"),
        ("127.0.0.1", "127.0.0.1:443"),
        ("127.0.0.1", "https://example.com:10009"),
    ] {
        let (status, _) = host
            .call(
                "api/devices",
                json!({"op":"host","name":"主机","ip":ip,"endpoint":endpoint}),
            )
            .await;
        assert!(!status.is_success());
    }
    host.host().await;
    let invite = host.invite().await;
    let other = Device::open().await;
    let code = invite.as_str().unwrap().replace("127.0.0.1", "11.20.30.40");
    for confirmed in [Value::Null, json!("127.0.0.1:18443")] {
        let (status, data) = other
            .call(
                "api/devices",
                json!({"op":"join","name":"设备","code":code,"confirmed":confirmed}),
            )
            .await;
        assert!(!status.is_success());
        assert!(data["error"].as_str().unwrap().contains("核对"));
    }
    host.devices(json!({"op":"shutdown"})).await;
}

#[tokio::test]
async fn peer_device_management_is_closed_by_default_and_cannot_self_authorize() {
    let host = Device::open().await;
    host.host().await;
    let mut phone = Device::open().await;
    let mut desktop = Device::open().await;
    let third = Device::open().await;
    join_with_code(&mut phone, &host).await;
    let issue = json!({"op":"members","action":"issue"});
    let access =
        |enabled| json!({"op":"set_client_access","permission":"devices","enabled":enabled});
    let initial = phone.data(json!({"op":"overview"})).await;
    assert_eq!(
        initial["client_access"],
        json!({"devices":false,"backup":false})
    );
    assert!(!phone.call("api", issue.clone()).await.0.is_success());
    host.devices(access(false)).await;
    assert!(!phone.call("api", issue.clone()).await.0.is_success());
    assert!(!phone.call("api", access(true)).await.0.is_success());
    assert!(!phone.call("api/devices", access(true)).await.0.is_success());
    host.devices(json!({"op":"set_client_access","permission":"backup","enabled":true}))
        .await;
    assert!(!phone.call("api", issue.clone()).await.0.is_success());
    host.devices(access(true)).await;
    let current = phone.data(json!({"op":"overview"})).await;
    assert_eq!(
        current["client_access"],
        json!({"devices":true,"backup":true})
    );
    assert!(current["revision"].as_i64() > initial["revision"].as_i64());
    let code = phone.data(issue.clone()).await;
    let more = json!({"op":"members","action":"list"});
    assert_eq!(phone.data(more.clone()).await["code_id"], code["id"]);
    desktop
        .devices(json!({"op":"join","name":"家中电脑","code":code["code"]}))
        .await;
    desktop.scope = desktop.devices(json!({"op":"poll"})).await["active"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let own_invitation = desktop.data(issue.clone()).await;
    assert!(own_invitation["code"].is_string());
    phone
        .data(json!({"op":"members","action":"cancel","id":own_invitation["id"]}))
        .await;
    assert_eq!(
        desktop.data(more.clone()).await["code_id"],
        own_invitation["id"]
    );
    desktop
        .data(json!({"op":"members","action":"cancel","id":own_invitation["id"]}))
        .await;
    assert!(desktop.data(more.clone()).await["code_id"].is_null());
    let devices = phone.data(more.clone()).await;
    assert_eq!(devices["peers"].as_array().unwrap().len(), 2);
    assert_eq!(devices["peers"][1]["device"]["name"], "家中电脑");
    let owner =
        host.devices(json!({"op":"status"})).await["host"]["peers"][0]["device"]["id"].clone();
    let remove = |id: &Value| json!({"op":"members","action":"remove","id":id});
    assert!(!phone.call("api", remove(&owner)).await.0.is_success());
    assert!(
        !desktop
            .call("api", remove(&json!(desktop.scope)))
            .await
            .0
            .is_success()
    );
    assert_eq!(
        desktop.data(more.clone()).await["peers"][0]["device"]["id"],
        owner
    );
    assert!(
        !phone
            .call(
                "api",
                json!({"op":"members","action":"issue","manager":true})
            )
            .await
            .0
            .is_success()
    );
    let pending = phone.data(issue.clone()).await;
    assert!(
        third
            .devices(json!({"op":"join","name":"等待确认","code":pending["code"]}))
            .await["waiting"]["preapproved"]
            == true
    );
    host.devices(access(false)).await;
    assert!(
        !third
            .call("api/devices", json!({"op":"poll"}))
            .await
            .0
            .is_success()
    );
    assert!(
        !phone
            .call("api", remove(&devices["peers"][1]["device"]["id"]))
            .await
            .0
            .is_success()
    );
    assert!(!desktop.call("api", issue.clone()).await.0.is_success());
    assert_eq!(
        desktop.data(json!({"op":"overview"})).await["client_access"],
        json!({"devices":false,"backup":true})
    );
    host.devices(access(true)).await;
    phone
        .data(remove(&devices["peers"][1]["device"]["id"]))
        .await;
    assert!(
        !desktop
            .call("api", json!({"op":"overview"}))
            .await
            .0
            .is_success()
    );
    let second_code = phone.data(issue).await;
    host.devices(json!({"op":"remove","id":owner})).await;
    assert!(
        !third
            .call(
                "api/devices",
                json!({"op":"join","name":"撤销前的码","code":second_code["code"]})
            )
            .await
            .0
            .is_success()
    );
    host.devices(json!({"op":"shutdown"})).await;
}

#[tokio::test]
async fn same_name_is_not_identity_and_renames_reach_every_device() {
    let host = Device::open().await;
    host.host().await;
    let mut a = Device::open().await;
    let mut b = Device::open().await;
    join_with_code(&mut a, &host).await;
    join_with_code(&mut b, &host).await;
    // Peer device management is closed by default; this test covers behavior after the host enables it.
    host.devices(json!({"op":"set_client_access","permission":"devices","enabled":true}))
        .await;
    let list = json!({"op":"members","action":"list"});
    let all = a.data(list.clone()).await;
    let x = &all["peers"][0];
    let y = &all["peers"][1];
    let id_a = &x["device"]["id"];
    let id_b = &y["device"]["id"];
    assert_ne!(id_a, id_b);
    assert_eq!(all["self_id"], *id_a);
    assert_eq!(b.data(list.clone()).await["self_id"], *id_b);
    assert_eq!(x["device"]["name"], y["device"]["name"]);
    assert_ne!(x["label"], y["label"]);
    assert_eq!(all["primary"]["device"]["id"], a.scope);
    assert!(x["device"]["architecture"].is_string());
    assert_eq!(x["executor"], false);
    let rename =
        |id: &Value, name: &str| json!({"op":"members","action":"rename","id":id,"name":name});
    for invalid in ["  ", "不\n行", "隐藏\u{200b}", &"长".repeat(41)] {
        assert!(!a.call("api", rename(id_b, invalid)).await.0.is_success());
    }
    assert!(
        !a.call("api", rename(&json!("新设备"), "找错设备"))
            .await
            .0
            .is_success()
    );
    a.data(rename(id_b, "  实验台  ")).await;
    b.data(rename(&json!(a.scope), "云端")).await;
    assert_eq!(
        a.data(json!({"op":"overview"})).await["linked"]["name"],
        "云端"
    );
    let all = b.data(list.clone()).await;
    assert_eq!(all["peers"][0]["device"]["name"], "新设备");
    assert_eq!(all["peers"][1]["device"]["name"], "实验台");
    assert_eq!(all["peers"][1]["device"]["id"], *id_b);
    host.devices(json!({"op":"rename","id":id_a,"name":"随身机"}))
        .await;
    host.devices(json!({"op":"set_client_access","permission":"devices","enabled":false}))
        .await;
    assert!(!a.call("api", rename(id_b, "不能改")).await.0.is_success());
    assert!(
        !a.call("api", rename(&json!(a.scope), "不能改"))
            .await
            .0
            .is_success()
    );
    assert_eq!(
        b.data(list.clone()).await["peers"][0]["device"]["name"],
        "随身机"
    );
    b.data(rename(id_b, "我自己")).await;
    assert!(
        !b.call(
            "api/devices",
            json!({"op":"rename","id":id_a,"name":"不能绕过"})
        )
        .await
        .0
        .is_success()
    );
    host.devices(json!({"op":"remove","id":id_a})).await;
    assert!(!a.call("api", list.clone()).await.0.is_success());
    assert_eq!(b.data(list).await["peers"][0]["device"]["name"], "我自己");
    host.devices(json!({"op":"shutdown"})).await;
}
