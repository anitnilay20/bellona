//! Importing data from other browsers. Readers only parse; merging into the
//! [`Library`](crate::Library) and writing cookies to the web engine happen elsewhere.

pub mod binarycookies;
pub mod netscape;
pub mod safari;

use std::path::{Path, PathBuf};

use crate::library::Entry;

#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    /// macOS privacy protection (TCC) blocked the read: the app needs Full Disk Access.
    #[error("macOS blocked access to {0}. Give the app Full Disk Access to import from Safari.")]
    NeedsFullDiskAccess(PathBuf),
    #[error("{0} was not found")]
    NotFound(PathBuf),
    #[error("couldn't read {path}: {message}")]
    Invalid { path: PathBuf, message: String },
}

impl ImportError {
    pub(crate) fn invalid(path: &Path, message: impl ToString) -> Self {
        Self::Invalid {
            path: path.to_path_buf(),
            message: message.to_string(),
        }
    }

    pub(crate) fn io(path: &Path, err: std::io::Error) -> Self {
        match err.kind() {
            std::io::ErrorKind::PermissionDenied => Self::NeedsFullDiskAccess(path.to_path_buf()),
            std::io::ErrorKind::NotFound => Self::NotFound(path.to_path_buf()),
            _ => Self::invalid(path, err),
        }
    }

    pub fn needs_full_disk_access(&self) -> bool {
        matches!(self, Self::NeedsFullDiskAccess(_))
    }
}

pub(crate) fn read_file(path: &Path) -> Result<Vec<u8>, ImportError> {
    std::fs::read(path).map_err(|e| ImportError::io(path, e))
}

/// A cookie read from another browser.
#[derive(Clone, Debug, PartialEq)]
pub struct ImportedCookie {
    pub name: String,
    pub value: String,
    /// As stored, e.g. `.example.com` for domain cookies or `example.com` for host-only.
    pub domain: String,
    pub path: String,
    /// Unix seconds.
    pub expires: f64,
    pub secure: bool,
    pub http_only: bool,
}

/// Everything read from one source. Each part is independent: one can fail while
/// the others succeed.
#[derive(Default)]
pub struct ImportData {
    pub bookmarks: Option<Result<Vec<Entry>, ImportError>>,
    /// Most recent first.
    pub history: Option<Result<Vec<Entry>, ImportError>>,
    pub cookies: Option<Result<Vec<ImportedCookie>, ImportError>>,
}

impl ImportData {
    /// Whether any part failed only because of missing Full Disk Access.
    pub fn needs_full_disk_access(&self) -> bool {
        fn fda<T>(r: &Option<Result<T, ImportError>>) -> bool {
            matches!(r, Some(Err(e)) if e.needs_full_disk_access())
        }
        fda(&self.bookmarks) || fda(&self.history) || fda(&self.cookies)
    }
}

/// Which parts to import.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ImportSelection {
    pub bookmarks: bool,
    pub history: bool,
    pub cookies: bool,
}

impl ImportSelection {
    pub const ALL: Self = Self {
        bookmarks: true,
        history: true,
        cookies: true,
    };
}
