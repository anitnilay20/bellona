//! Filter list subscriptions: downloading, caching in the data folder and refreshing.

use std::{
    path::PathBuf,
    time::{Duration, SystemTime},
};

use crate::paths;

/// Lists older than this are downloaded again.
pub const MAX_AGE: Duration = Duration::from_secs(4 * 24 * 60 * 60);

/// The offline baseline, always included with ad blocking.
pub const BUILTIN: &str = include_str!("builtin.txt");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilterList {
    /// Ads.
    EasyList,
    /// Tracking scripts and pixels.
    EasyPrivacy,
}

impl FilterList {
    pub fn name(self) -> &'static str {
        match self {
            Self::EasyList => "EasyList",
            Self::EasyPrivacy => "EasyPrivacy",
        }
    }

    pub fn url(self) -> &'static str {
        match self {
            Self::EasyList => "https://easylist.to/easylist/easylist.txt",
            Self::EasyPrivacy => "https://easylist.to/easylist/easyprivacy.txt",
        }
    }

    fn file_name(self) -> &'static str {
        match self {
            Self::EasyList => "easylist.txt",
            Self::EasyPrivacy => "easyprivacy.txt",
        }
    }

    pub fn cache_path(self) -> PathBuf {
        paths::data_dir().join("filters").join(self.file_name())
    }
}

pub struct LoadedList {
    pub list: FilterList,
    /// `None` when the list was never downloaded and downloading failed.
    pub text: Option<String>,
    pub updated: Option<SystemTime>,
    /// Why the latest download failed, if it did (a cached copy may still be in `text`).
    pub error: Option<String>,
}

/// Returns the cached list, downloading it first when it's missing, stale or `force`d.
/// Falls back to the cached copy when the download fails. Blocking: call off the UI thread.
pub fn load(list: FilterList, force: bool) -> LoadedList {
    let path = list.cache_path();
    let cached_at = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
    let stale = cached_at.is_none_or(|t| t.elapsed().map_or(true, |age| age > MAX_AGE));
    let mut error = None;
    if force || stale {
        match download(list) {
            Ok(text) => {
                let _ = std::fs::create_dir_all(path.parent().unwrap());
                let tmp = path.with_extension("tmp");
                if std::fs::write(&tmp, &text)
                    .and_then(|_| std::fs::rename(&tmp, &path))
                    .is_ok()
                {
                    return LoadedList {
                        list,
                        text: Some(text),
                        updated: Some(SystemTime::now()),
                        error: None,
                    };
                }
            }
            Err(err) => error = Some(err),
        }
    }
    let text = std::fs::read_to_string(&path).ok();
    LoadedList {
        list,
        updated: text.as_ref().and(cached_at),
        text,
        error,
    }
}

fn download(list: FilterList) -> Result<String, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(30)))
        .user_agent("gpui-browser")
        .build()
        .into();
    let mut response = agent.get(list.url()).call().map_err(|e| e.to_string())?;
    let text = response
        .body_mut()
        .with_config()
        .limit(32 * 1024 * 1024)
        .read_to_string()
        .map_err(|e| e.to_string())?;
    if !looks_like_filter_list(&text) {
        return Err(format!("{} didn't return a filter list", list.url()));
    }
    Ok(text)
}

fn looks_like_filter_list(text: &str) -> bool {
    let head: String = text.chars().take(2000).collect();
    head.trim_start().starts_with("[Adblock") || head.contains("! Title:")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_filter_lists() {
        assert!(looks_like_filter_list(
            "[Adblock Plus 2.0]\n! Title: EasyList\n"
        ));
        assert!(!looks_like_filter_list(
            "<!doctype html><html>captive portal</html>"
        ));
        assert!(looks_like_filter_list(BUILTIN));
    }
}
