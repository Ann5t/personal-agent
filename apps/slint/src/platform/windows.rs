//! Win32 application data and audio. Winit owns the window.
pub fn data_dir() -> Option<std::path::PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .or_else(|| std::env::var_os("HOME"))
        .map(Into::into)
}
pub mod audio {
    use crate::Chat;
    use std::{io, time::Duration};

    #[link(name = "winmm")]
    unsafe extern "system" {
        fn PlaySoundW(name: *const u16, module: usize, flags: u32) -> i32;
    }
    thread_local! {
        static CURRENT: RefCell<Option<(Vec<u8>,std::time::Instant)>>=const{RefCell::new(None)};
    }
    use std::cell::RefCell;
    pub fn stop() {
        if CURRENT.with_borrow(|c| c.is_some()) {
            unsafe {
                PlaySoundW(std::ptr::null(), 0, 0);
            }
            CURRENT.set(None);
        }
    }
    pub fn play(data: Vec<u8>, _: u64) -> io::Result<()> {
        // SND_MEMORY | SND_ASYNC | SND_NODEFAULT. Retain the allocation until stop.
        let until =
            std::time::Instant::now() + Duration::from_secs_f64((data.len() - 44) as f64 / 32000.0);
        if unsafe { PlaySoundW(data.as_ptr().cast(), 0, 7) } == 0 {
            return Err(io::Error::other("audio unavailable"));
        }
        CURRENT.set(Some((data, until)));
        Ok(())
    }
    pub fn tick(ui: &Chat) {
        if CURRENT.with_borrow(|c| {
            c.as_ref()
                .is_some_and(|(_, until)| std::time::Instant::now() >= *until)
        }) {
            crate::playback::stop(ui);
        }
    }
}
