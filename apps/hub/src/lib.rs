//! Single-user local service with an embedded offline client.
#[cfg(target_os = "android")]
mod android;
mod assistant;
mod backup;
mod chatgpt;
mod commands;
#[cfg(not(target_os = "android"))]
pub mod desktop;
mod devices;
mod downloads;
mod engine;
mod goals;
mod inbox;
mod inspect;
mod mobile_update;
mod originals;
#[cfg(not(target_os = "android"))]
mod packages;
mod public;
mod releases;
mod server;
mod thumbnail;
mod transcript;
mod visual;

use agent_providers::Transport;
use agent_storage::Store;
use anyhow::{Context, Result};
use std::{
    fs::{self, File, OpenOptions},
    path::Path,
    sync::Arc,
};
use tokio::{net::TcpListener, sync::watch};

#[derive(Clone)]
pub struct App {
    plan: Arc<chatgpt::Plan>,
    transfers: Arc<backup::Transfers>,
    links: Arc<tokio::sync::Mutex<devices::Links>>,
    db: Store,
    http: Transport,
    clock: watch::Sender<i64>,
    _guard: Arc<File>,
}

pub struct Running {
    pub url: String,
    pub server: tokio::task::JoinHandle<std::io::Result<()>>,
}

impl App {
    pub fn open(dir: &Path, key: Option<[u8; 32]>) -> Result<Self> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(dir)?;
        }
        #[cfg(not(unix))]
        fs::create_dir_all(dir)?;
        let guard = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(dir.join("active.lock"))?;
        guard
            .try_lock()
            .context("个人助手已在使用这个数据目录，请返回原窗口。")?;
        let db = Store::with_secret(dir, key)?;
        #[cfg(not(target_os = "android"))]
        let db = db.with_extractor(agent_runner::paper::extract);
        let (clock, _) = watch::channel(db.revision()?);
        // Every committed revision bump wakes revision long polls directly.
        // Doing this at the Store boundary means callers cannot forget a
        // notification, while reads and no-op writes never send one.
        let db = {
            let clock = clock.clone();
            db.with_observer(move |revision| advance_revision(&clock, revision))
        };
        let links = devices::Links::load(&db, dir)?;
        Ok(App {
            plan: Arc::new(chatgpt::Plan::new()?),
            transfers: Arc::default(),
            links: Arc::new(tokio::sync::Mutex::new(links)),
            db,
            http: Transport::new()?,
            clock,
            _guard: Arc::new(guard),
        })
    }

    fn changed(&self) {
        if let Ok(rev) = self.db.revision() {
            advance_revision(&self.clock, rev);
        }
    }

    pub async fn start(self, port: u16) -> Result<Running> {
        let listener = TcpListener::bind(("127.0.0.1", port))
            .await
            .context("本地端口不可用")?;
        let port = listener.local_addr()?.port();
        let token = format!("{}{}", agent_protocol::new_id(), agent_protocol::new_id());
        let url = format!("http://127.0.0.1:{port}/#{token}");
        let owner = Arc::new(self);
        owner.resume_host().await;
        owner.start_workers();
        inbox::launch(Arc::downgrade(&owner));
        let router = server::router(owner, port, &token);
        let server = tokio::spawn(async move { axum::serve(listener, router).await });
        Ok(Running { url, server })
    }
}

fn advance_revision(clock: &watch::Sender<i64>, revision: i64) {
    clock.send_if_modified(|current| {
        if *current < revision {
            *current = revision;
            true
        } else {
            false
        }
    });
}

pub fn runtime() -> Result<tokio::runtime::Runtime> {
    Ok(tokio::runtime::Builder::new_multi_thread()
        .worker_threads(3)
        .enable_all()
        .thread_name("personal-agent")
        .build()?)
}
