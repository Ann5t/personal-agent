//! Native capabilities used by the Rust client. New hosts start with no
//! permission, no file paths and no notification delivery. Only the selected
//! adapter is linked. Business decisions and receipts stay in the client.
use crate::{Chat, files::Upload};
use serde_json::Value;
use std::path::PathBuf;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Delivery {
    Taskbar,
    System,
    Unavailable,
}

pub type Target = (PathBuf, tempfile::NamedTempFile);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Publication {
    Saved,
    #[cfg(any(target_os = "android", test))]
    Pending,
    Failed,
}

pub trait Services {
    fn can_scan() -> bool { false }
    const FILES: bool = false;
    const DELIVERY: Delivery = Delivery::Unavailable;

    // Mobile shells bind the application-owned directory before creating Slint.
    fn stdio() -> bool {
        false
    }
    fn data_dir() -> Option<PathBuf> {
        None
    }
    fn invitations(_ui: &Chat) {}
    fn export(ui: &Chat, _line: &str) {
        ui.set_peer_feedback("请使用连接码或二维码".into());
    }
    fn browse(_url: &url::Url) -> bool {
        false
    }
    fn pick(ui: &Chat, _sending: &Upload, _shared: bool) {
        ui.set_file_notice("当前平台暂不支持选择文件".into());
    }
    fn cancel_picker() {}
    fn destination(ui: &Chat, _name: &str) -> Option<Target> {
        ui.set_file_notice("当前平台暂不支持保存文件".into());
        None
    }
    fn publish(_target: PathBuf, _file: tempfile::NamedTempFile) -> bool {
        false
    }
    fn publish_download(
        target: PathBuf,
        file: tempfile::NamedTempFile,
        _print_request: i32,
    ) -> Publication {
        if Self::publish(target, file) {
            Publication::Saved
        } else {
            Publication::Failed
        }
    }
    fn watch_drops(_ui: &Chat, _submit: impl Fn(&Chat, PathBuf) + 'static) {}
    fn audio_tick(_ui: &Chat) {}
    fn configure_notifications(_ui: &Chat) {}
    /// Called after an authenticated connection, never from a cached view.
    fn connected(_push: bool) {}
    fn taskbar(_ui: &Chat, _show: bool) {}
    fn resume() {}
    async fn wait_before_connect() {}
    fn background_message(_event: &Value) {}
    fn reconcile_notifications(_index: &Value) {}
    fn revoke_notifications() {}
}
