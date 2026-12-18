//! Where the browser keeps its files, plus small JSON load/save helpers.

use std::path::{Path, PathBuf};

use serde::{Serialize, de::DeserializeOwned};

static DATA_DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Keeps the browser's files in `dir` instead of the default. Takes effect only before
/// the first file is read (call it before [`crate::init`]); returns false after that.
pub fn set_data_dir(dir: PathBuf) -> bool {
    DATA_DIR.set(dir).is_ok()
}

/// Where the browser keeps settings, history, passkeys and the rest. By default
/// `~/Library/Application Support/gpui-browser` on macOS, the XDG data dir on Linux.
pub fn data_dir() -> PathBuf {
    DATA_DIR
        .get_or_init(|| {
            dirs::data_dir()
                .unwrap_or_else(std::env::temp_dir)
                .join("gpui-browser")
        })
        .clone()
}

pub fn data_file(name: &str) -> PathBuf {
    data_dir().join(name)
}

pub fn load_json<T: DeserializeOwned + Default>(path: &Path) -> T {
    std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

pub fn save_json<T: Serialize>(path: &Path, value: &T) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let bytes = serde_json::to_vec_pretty(value).map_err(std::io::Error::other)?;
    // Write to a temp file and rename, so a crash never leaves half a file behind.
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(tmp, path)
}
