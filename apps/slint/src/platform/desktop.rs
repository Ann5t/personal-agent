//! Winit owns the drawable client area, native text input, DPI and resizing
//! for both Windows and Linux. Do not subtract non-client space a second time.
use crate::Chat;
use slint::ComponentHandle;

pub fn run() -> Result<(), slint::PlatformError> {
    #[cfg(pa_linux_face)]
    super::fonts::prepare()?;
    let ui = super::open()?;
    let _timer = crate::install_chat(&ui);
    let result = ui.run();
    crate::playback::stop(&ui);
    result
}

fn attention(ui: &Chat, show: bool) {
    use slint::winit_030::{WinitWindowAccessor, winit::window::UserAttentionType};
    let _ = ui.window().with_winit_window(|w| {
        w.request_user_attention(show.then_some(UserAttentionType::Informational))
    });
}

#[cfg(not(windows))]
use super::linux as os;
#[cfg(windows)]
use super::windows as os;
use super::{Delivery, Services, Target};
use crate::{files::Upload, invitation};
use std::path::PathBuf;

pub struct Native;
impl Services for Native {
    const FILES: bool = true;
    const DELIVERY: Delivery = Delivery::Taskbar;
    fn stdio() -> bool {
        std::env::args_os().any(|a| a == "--stdio")
    }
    fn data_dir() -> Option<PathBuf> {
        std::env::var_os("PA_CLIENT_HOME")
            .map(PathBuf::from)
            .or_else(|| os::data_dir().map(|p| p.join("PersonalAgent/client")))
    }
    fn browse(url: &url::Url) -> bool {
        webbrowser::open(url.as_str()).is_ok()
    }
    fn taskbar(ui: &Chat, show: bool) {
        attention(ui, show)
    }
    #[cfg(windows)]
    fn audio_tick(ui: &Chat) {
        os::audio::tick(ui)
    }
    fn invitations(ui: &Chat) {
        let weak = ui.as_weak();
        let import = move |path: PathBuf| {
            let Some(ui) = weak.upgrade() else { return };
            match std::fs::read_to_string(path) {
                Ok(data) if invitation(&data).is_ok() => {
                    ui.set_invited_host(data.split_whitespace().nth(1).unwrap_or_default().into());
                    ui.set_invitation(data.trim().into());
                    ui.set_pair_error("".into());
                }
                _ => ui.set_pair_error("无法读取，请选择服务端生成的邀请文件".into()),
            }
        };
        if ui.get_pairing() && let Some(path) = std::env::args_os().nth(1)
            && path != "--stdio"
        {
            import(path.into());
        }
        ui.on_import_invite(move || {
            if let Some(path) = rfd::FileDialog::new()
                .add_filter("Personal Agent", &["pa1"])
                .pick_file()
            {
                import(path);
            }
        });
    }
    fn export(ui: &Chat, line: &str) {
        let status = if let Some(path) = rfd::FileDialog::new()
            .set_title("保存一次性邀请")
            .set_file_name("PersonalAgent.pa1")
            .add_filter("Personal Agent", &["pa1"])
            .save_file()
        {
            let result = (|| -> std::io::Result<()> {
                use std::io::Write;
                let mut file = tempfile::NamedTempFile::new_in(
                    path.parent().ok_or(std::io::ErrorKind::InvalidInput)?,
                )?;
                file.write_all(line.as_bytes())?;
                file.persist_noclobber(&path)?;
                Ok(())
            })();
            if result.is_ok() {
                "已保存。在新设备的连接页导入此文件。"
            } else {
                "保存失败。请换一个未使用的文件名。"
            }
        } else {
            ""
        };
        ui.set_peer_feedback(status.into());
    }

    fn pick(ui: &Chat, sending: &Upload, shared: bool) {
        let Some(path) = rfd::FileDialog::new().pick_file() else {
            return;
        };
        let Ok(file) = std::fs::File::open(&path) else {
            ui.set_status("无法打开文件，请检查读取权限。".into());
            return;
        };
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        crate::files::begin(ui, sending, file, name, shared);
    }
    fn destination(ui: &Chat, name: &str) -> Option<Target> {
        let path = rfd::FileDialog::new().set_file_name(name).save_file()?;

        let Some(file) = path
            .parent()
            .filter(|_| !path.exists())
            .and_then(|dir| tempfile::NamedTempFile::new_in(dir).ok())
        else {
            ui.set_status("无法保存，请选择未被占用的新文件名。".into());
            return None;
        };

        Some((path, file))
    }
    fn publish(target: PathBuf, file: tempfile::NamedTempFile) -> bool {
        file.as_file().sync_all().is_ok() && file.persist_noclobber(target).is_ok()
    }
    fn watch_drops(ui: &Chat, submit: impl Fn(&Chat, PathBuf) + 'static) {
        use slint::winit_030::{EventResult, WinitWindowAccessor, winit::event::WindowEvent};
        let weak = ui.as_weak();
        ui.window().on_winit_window_event(move |_, event| {
            let Some(ui) = weak.upgrade() else {
                return EventResult::Propagate;
            };
            match event {
                WindowEvent::Focused(state) => crate::attention::focus(*state),
                WindowEvent::HoveredFile(_) => ui.set_hover_file(ui.invoke_accepts_drop()),
                WindowEvent::HoveredFileCancelled => ui.set_hover_file(false),
                WindowEvent::DroppedFile(path) => {
                    ui.set_hover_file(false);
                    submit(&ui, path.clone());
                }
                _ => {}
            }
            EventResult::Propagate
        });
    }
}
