//! Leave room on both the history volume and the scratch volume, even when
//! work is delegated. Never promise that a racing writer cannot fill a disk.
use std::path::Path;
const MIB: u64 = 1024 * 1024;
pub(super) fn enough(free: u64, total: u64, extra: u64) -> bool {
    free >= (total / 4)
        .min(10 * 1024 * MIB)
        .saturating_add(8 * MIB)
        .saturating_add(extra)
}
pub(in crate::execution) fn ready(db: &str, bytes: u64) -> bool {
    let Some(parent) = Path::new(db).parent() else {
        return false;
    };
    space(parent).is_some_and(|(f, t)| enough(f, t, 0))
        && space(&std::env::temp_dir()).is_some_and(|(f, t)| enough(f, t, bytes))
}
#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
fn space(dir: &Path) -> Option<(u64, u64)> {
    super::super::sandbox::space(dir).ok()
}

#[cfg(windows)]
fn space(dir: &Path) -> Option<(u64, u64)> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetDiskFreeSpaceExW(
            path: *const u16,
            available: *mut u64,
            total: *mut u64,
            free: *mut u64,
        ) -> i32;
    }
    let path = dir.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
    let (mut free, mut size) = (0, 0);
    // SAFETY: path is terminated and lives across this synchronous call.
    (unsafe { GetDiskFreeSpaceExW(path.as_ptr(), &mut free, &mut size, std::ptr::null_mut()) } != 0)
        .then_some((free, size))
}
#[cfg(not(any(
    windows,
    all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    )
)))]
fn space(_: &Path) -> Option<(u64, u64)> {
    None
}
