use agent_hub::{App, Running};
use axum::{
    Json, Router,
    extract::State,
    http::{HeaderMap, StatusCode},
    routing::{get, post},
};
use reqwest::{Client, RequestBuilder};
use serde_json::{Value, json};
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tempfile::{TempDir, tempdir};
use tokio::net::TcpListener;

struct Session {
    _folder: TempDir,
    running: Running,
    client: Client,
}

impl Session {
    async fn open() -> Self {
        let folder = tempdir().unwrap();
        let running = App::open(folder.path(), None)
            .unwrap()
            .start(0)
            .await
            .unwrap();
        Self {
            _folder: folder,
            running,
            client: Client::new(),
        }
    }
    fn root(&self) -> (&str, &str) {
        self.running.url.split_once('#').unwrap()
    }
    fn api(&self, value: Value) -> RequestBuilder {
        let (root, key) = self.root();
        self.client
            .post(format!("{root}api"))
            .bearer_auth(key)
            .json(&value)
    }
    async fn call(&self, value: Value) -> Value {
        let response = self.api(value).send().await.unwrap();
        let status = response.status();
        let data: Value = response.json().await.unwrap();
        assert!(status.is_success(), "{data}");
        data
    }
    async fn wait_for(&self, space: &Value, state: &str) -> Value {
        for _ in 0..100 {
            let thread = self.call(json!({"op":"thread","id":space})).await;
            if let Some(answer) = thread["messages"].as_array().unwrap().last()
                && answer["phase"] == state
            {
                return answer.clone();
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("No state {state}");
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        self.running.server.abort();
    }
}

#[tokio::test]
async fn local_api_does_not_trust_other_pages_or_a_second_process() {
    let s = Session::open().await;
    assert!(App::open(s._folder.path(), None).is_err());
    let command = json!({"op":"overview"});
    let (root, _) = s.root();
    let unauthorized = s
        .client
        .post(format!("{root}api"))
        .json(&command)
        .send()
        .await
        .unwrap();
    assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);
    for (name, value) in [
        ("Host", "wrong.example"),
        ("Origin", "https://wrong.example"),
    ] {
        let bad = s
            .api(command.clone())
            .header(name, value)
            .send()
            .await
            .unwrap();
        assert_eq!(bad.status(), StatusCode::FORBIDDEN);
    }
    let bad = s
        .api(json!({"op":"discard","key":"private-test-key"}))
        .send()
        .await
        .unwrap();
    assert!(bad.status().is_client_error());
    assert!(!bad.text().await.unwrap().contains("private-test-key"));
    assert_eq!(s.call(command).await["spaces"], json!([]));
}

async fn answer(
    State(counter): State<Arc<AtomicUsize>>,
    headers: HeaderMap,
    Json(input): Json<Value>,
) -> impl axum::response::IntoResponse {
    counter.fetch_add(1, Ordering::Relaxed);
    assert_eq!(headers["authorization"], "Bearer test-credential");
    let latest = input["messages"].as_array().unwrap().last().unwrap()["content"]
        .as_str()
        .unwrap();
    if latest == "等待" {
        tokio::time::sleep(Duration::from_millis(600)).await;
    }
    let mut events = "data: {\"choices\":[{\"delta\":{\"content\":\"收到\"}}]}\n\n".to_string();
    if latest != "中断" {
        events.push_str("data: [DONE]\n\n");
    }
    ([("content-type", "text/event-stream")], events)
}

async fn setup(s: &Session) -> (Arc<AtomicUsize>, Value) {
    let count = Arc::new(AtomicUsize::default());
    let routes = Router::new()
        .route(
            "/v1/models",
            get(|| async { Json(json!({"data":[{"id":"test","name":"原厂名称"}]})) }),
        )
        .route("/v1/chat/completions", post(answer))
        .with_state(count.clone());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
    let mut input =
        json!({"service":{"name":"本机","api":"chat","endpoint":endpoint},"key":"test-credential"});
    let models = s.call(json!({"op":"discover","input":input})).await;
    assert_eq!(models[0]["name"], "原厂名称");
    input["service"]["models"] = models;
    s.call(json!({"op":"configure","input":input})).await;
    let info = s.call(json!({"op":"overview"})).await;
    assert!(!info.to_string().contains("test-credential"));
    (count, info["defaults"].clone())
}

#[tokio::test]
async fn send_late_draft_then_retry_once() {
    let s = Session::open().await;
    let (count, choice) = setup(&s).await;
    let save = json!({"op":"save_draft","draft":{"request":"123456789012","text":"问候"}});
    s.call(save.clone()).await;
    let send =
        json!({"op":"send","input":{"text":"问候","request":"123456789012","choice":choice}});
    let (a, b) = tokio::join!(s.call(send.clone()), s.call(send));
    assert_eq!(a, b);
    let answer = s.wait_for(&a["space"], "complete").await;
    assert_eq!(answer["body"], "收到");
    assert_eq!(count.load(Ordering::Relaxed), 1);
    s.call(save).await;
    assert_eq!(s.call(json!({"op":"draft"})).await["text"], "");
}

#[tokio::test]
async fn partial_response_is_kept_and_a_stopped_response_cannot_overwrite() {
    let s = Session::open().await;
    let (_counter, choice) = setup(&s).await;
    let send = |text: &str| json!({"op":"send","input":{"text":text,"request":agent_protocol::new_id(),"choice":choice}});
    let a = s.call(send("中断")).await;
    let answer = s.wait_for(&a["space"], "failed").await;
    assert_eq!(answer["body"], "收到");
    let b = s.call(send("等待")).await;
    s.wait_for(&b["space"], "running").await;
    assert_eq!(s.call(json!({"op":"stop","id":b["answer"]})).await, true);
    tokio::time::sleep(Duration::from_millis(720)).await;
    assert_eq!(s.wait_for(&b["space"], "stopped").await["body"], "");
}

#[tokio::test]
async fn changes_long_poll_wakes_after_device_setting_change() {
    let s = Session::open().await;
    let (root, key) = s.root();
    let before = s.call(json!({"op":"overview"})).await["revision"]
        .as_i64()
        .unwrap();
    let long_poll = {
        let client = s.client.clone();
        let url = format!("{root}api/changes?after={before}");
        let key = key.to_string();
        tokio::spawn(async move {
            client
                .get(url)
                .bearer_auth(key)
                .send()
                .await
                .unwrap()
                .json::<Value>()
                .await
                .unwrap()
        })
    };
    // CreateLocal is a device settings change that used to neither bump the
    // revision nor wake a waiter.
    let response = s
        .client
        .post(format!("{root}api/devices"))
        .bearer_auth(key)
        .json(&json!({"op":"create_local"}))
        .send()
        .await
        .unwrap();
    assert!(
        response.status().is_success(),
        "create_local failed: {}",
        response.text().await.unwrap()
    );
    let changed = tokio::time::timeout(Duration::from_secs(2), long_poll)
        .await
        .expect("the /api/changes waiter was not woken")
        .unwrap();
    assert!(
        changed["revision"].as_i64().unwrap() > before,
        "a real device setting change must publish a newer revision: {changed}"
    );
}
