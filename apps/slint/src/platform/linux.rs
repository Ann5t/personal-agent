//! Linux client data. Preserve the current location on existing installations.
pub fn data_dir() -> Option<std::path::PathBuf> {
    std::env::var_os("HOME").map(Into::into)
}
