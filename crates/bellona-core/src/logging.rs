//! Dual-sink logging (`stderr` + daily rotating log file) built on `tracing`.
//!
//! Logs are written to `stderr` for terminal visibility and to daily-rotated
//! files under [`log_dir()`] (`<config_root>/logs/bellona.log.YYYY-MM-DD`).

use std::path::{Path, PathBuf};
use std::sync::Once;
use tracing_appender::non_blocking::WorkerGuard;
use tracing_appender::rolling::{RollingFileAppender, Rotation};
use tracing_subscriber::EnvFilter;
use tracing_subscriber::fmt;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

/// Default number of daily log files retained by automatic rotation.
pub const DEFAULT_MAX_LOG_FILES: usize = 7;

/// Keeps the non-blocking file appender worker alive until dropped.
///
/// Bind the returned [`LogGuard`] in `main()` (e.g. `let _guard = logging::init(...)`)
/// so buffered log lines flush cleanly on exit.
pub struct LogGuard {
    _file_guard: Option<WorkerGuard>,
}

/// Directory where Bellona stores its rotating log files.
pub fn log_dir() -> PathBuf {
    crate::config_dir::config_root()
        .unwrap_or_else(|| PathBuf::from(".bellona"))
        .join("logs")
}

/// Initializes global `tracing` subscribers writing to both `stderr` and a
/// daily rotating file under [`log_dir()`], plus a panic hook that logs panics.
///
/// Safe to call multiple times; subsequent calls are no-ops.
pub fn init(default_filter: &str) -> LogGuard {
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new(default_filter));

    let stderr_layer = fmt::layer()
        .with_writer(std::io::stderr)
        .with_target(true);

    let dir = log_dir();
    let (file_layer, file_guard) = match std::fs::create_dir_all(&dir) {
        Ok(()) => match RollingFileAppender::builder()
            .rotation(Rotation::DAILY)
            .filename_prefix("bellona.log")
            .max_log_files(DEFAULT_MAX_LOG_FILES)
            .build(&dir)
        {
            Ok(appender) => {
                let (non_blocking, guard) = tracing_appender::non_blocking(appender);
                let layer = fmt::layer()
                    .with_writer(non_blocking)
                    .with_ansi(false)
                    .with_target(true);
                (Some(layer), Some(guard))
            }
            Err(err) => {
                eprintln!(
                    "bellona: failed to initialize log file appender in {}: {err}",
                    dir.display()
                );
                (None, None)
            }
        },
        Err(err) => {
            eprintln!(
                "bellona: failed to create log directory {}: {err}",
                dir.display()
            );
            (None, None)
        }
    };

    let _ = tracing_subscriber::registry()
        .with(filter)
        .with(stderr_layer)
        .with(file_layer)
        .try_init();

    install_panic_hook();

    LogGuard {
        _file_guard: file_guard,
    }
}

fn install_panic_hook() {
    static PANIC_HOOK: Once = Once::new();
    PANIC_HOOK.call_once(|| {
        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let payload = info
                .payload()
                .downcast_ref::<&str>()
                .copied()
                .or_else(|| info.payload().downcast_ref::<String>().map(String::as_str))
                .unwrap_or("unknown panic");
            if let Some(loc) = info.location() {
                tracing::error!(
                    file = loc.file(),
                    line = loc.line(),
                    column = loc.column(),
                    "Panic: {payload}"
                );
            } else {
                tracing::error!("Panic: {payload}");
            }
            prev(info);
        }));
    });
}

/// Deletes older `bellona.log*` files in [`log_dir()`], keeping the
/// `keep_latest` most recently modified files. Returns the number of files removed.
pub fn clear_old_logs(keep_latest: usize) -> std::io::Result<usize> {
    prune_logs_in(&log_dir(), keep_latest)
}

/// Deletes older `bellona.log*` files in `dir`, keeping the `keep_latest`
/// most recently modified files.
pub fn prune_logs_in(dir: &Path, keep_latest: usize) -> std::io::Result<usize> {
    if !dir.is_dir() {
        return Ok(0);
    }

    let mut entries = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !name.starts_with("bellona.log") || !path.is_file() {
            continue;
        }
        let modified = entry
            .metadata()
            .and_then(|m| m.modified())
            .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
        entries.push((modified, path));
    }

    // Sort newest first, tie-breaking by file name descending (handles YYYY-MM-DD suffixes).
    entries.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));

    let mut removed = 0;
    for (_, path) in entries.into_iter().skip(keep_latest) {
        std::fs::remove_file(path)?;
        removed += 1;
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_dir_is_under_config_root() {
        let dir = log_dir();
        assert_eq!(dir.file_name().and_then(|s| s.to_str()), Some("logs"));
    }

    #[test]
    fn prune_logs_keeps_latest_and_ignores_other_files() {
        let dir = std::env::temp_dir().join(format!("bellona-log-prune-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();

        for day in ["2026-12-01", "2026-12-02", "2026-12-03"] {
            std::fs::write(dir.join(format!("bellona.log.{day}")), day).unwrap();
        }
        std::fs::write(dir.join("unrelated.txt"), "keep").unwrap();

        let removed = prune_logs_in(&dir, 1).unwrap();
        assert_eq!(removed, 2);
        assert!(dir.join("bellona.log.2026-12-03").is_file());
        assert!(!dir.join("bellona.log.2026-12-01").exists());
        assert!(!dir.join("bellona.log.2026-12-02").exists());
        assert!(dir.join("unrelated.txt").is_file());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
