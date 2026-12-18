//! Ad and tracker blocking.
//!
//! Filter lists (EasyList syntax) are converted into WebKit content blocker rules,
//! which the app compiles with `WKContentRuleListStore` and attaches to every web view.
//! WebKit then blocks requests and hides elements natively, before pages run any script.

pub mod convert;
pub mod lists;

use std::time::SystemTime;

use sha2::{Digest, Sha256};

pub use lists::FilterList;

/// What to block, from settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockerConfig {
    pub ads: bool,
    pub trackers: bool,
    /// Sites where blocking is off.
    pub allowlist: Vec<String>,
}

impl BlockerConfig {
    pub fn enabled(&self) -> bool {
        self.ads || self.trackers
    }
}

/// One compiled-list's worth of rules.
pub struct RuleSet {
    pub name: &'static str,
    /// Changes whenever the rules change, so WebKit's compiled cache can be reused.
    pub identifier: String,
    pub json: String,
    /// The same rules without element hiding, in case WebKit rejects a CSS selector.
    pub fallback_json: String,
    pub rules: usize,
}

pub struct Prepared {
    pub sets: Vec<RuleSet>,
    /// Download problems, per list.
    pub errors: Vec<String>,
    /// When the oldest list in use was downloaded.
    pub updated: Option<SystemTime>,
    pub lists: Vec<&'static str>,
}

/// Prefix of every identifier this browser stores in WebKit, for cleaning up old ones.
pub const IDENTIFIER_PREFIX: &str = "gpui-browser-";

/// Loads (downloading if needed) and converts the lists `config` asks for.
/// Blocking: call off the UI thread.
pub fn prepare(config: &BlockerConfig, force_download: bool) -> Prepared {
    let mut prepared = Prepared {
        sets: Vec::new(),
        errors: Vec::new(),
        updated: None,
        lists: Vec::new(),
    };
    let wanted: Vec<(&'static str, FilterList)> = [
        (config.ads, ("ads", FilterList::EasyList)),
        (config.trackers, ("trackers", FilterList::EasyPrivacy)),
    ]
    .into_iter()
    .filter_map(|(on, v)| on.then_some(v))
    .collect();

    for (name, list) in wanted {
        let loaded = lists::load(list, force_download);
        if let Some(err) = loaded.error {
            prepared.errors.push(format!("{}: {err}", list.name()));
        }
        if let Some(updated) = loaded.updated {
            prepared.updated = Some(prepared.updated.map_or(updated, |u| u.min(updated)));
            prepared.lists.push(list.name());
        }
        let mut text = loaded.text.unwrap_or_default();
        if name == "ads" {
            text.push('\n');
            text.push_str(lists::BUILTIN);
        }
        if text.trim().is_empty() {
            continue;
        }
        prepared.sets.push(rule_set(name, &text, &config.allowlist));
    }
    prepared
}

fn rule_set(name: &'static str, text: &str, allowlist: &[String]) -> RuleSet {
    let allow = convert::allowlist_rules(allowlist);
    let encode = |cosmetic: bool| {
        let mut c = convert::convert(text, cosmetic);
        c.rules.extend(allow.iter().cloned());
        (c.rules.len(), c.to_json())
    };
    let (rules, json) = encode(true);
    let (_, fallback_json) = encode(false);
    let digest = Sha256::digest(json.as_bytes());
    let hash: String = digest[..8].iter().map(|b| format!("{b:02x}")).collect();
    RuleSet {
        name,
        identifier: format!("{IDENTIFIER_PREFIX}{name}-{hash}"),
        json,
        fallback_json,
        rules,
    }
}

/// The host to put on the allowlist for a page URL (`www.` dropped).
pub fn site_of(url: &str) -> Option<String> {
    let host = url::Url::parse(url).ok()?.host_str()?.to_ascii_lowercase();
    Some(host.strip_prefix("www.").unwrap_or(&host).to_string())
}

/// Whether `url` is on a site in the allowlist (including its subdomains).
pub fn is_allowlisted(allowlist: &[String], url: &str) -> bool {
    let Some(host) = url::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_ascii_lowercase))
    else {
        return false;
    };
    allowlist
        .iter()
        .any(|site| host == *site || host.ends_with(&format!(".{site}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifiers_track_content() {
        let a = rule_set("ads", lists::BUILTIN, &[]);
        let b = rule_set("ads", lists::BUILTIN, &["example.com".into()]);
        assert_ne!(a.identifier, b.identifier);
        assert_eq!(b.rules, a.rules + 1);
        assert!(a.identifier.starts_with("gpui-browser-ads-"));
        assert!(a.fallback_json.len() < a.json.len());
        // The built-in list converts completely.
        assert_eq!(convert::convert(lists::BUILTIN, true).skipped, 0);
    }

    #[test]
    fn allowlist_matching() {
        let list = vec!["example.com".to_string()];
        assert!(is_allowlisted(&list, "https://www.example.com/a"));
        assert!(is_allowlisted(&list, "https://example.com/"));
        assert!(!is_allowlisted(&list, "https://notexample.com/"));
        assert_eq!(
            site_of("https://www.Example.com/x").as_deref(),
            Some("example.com")
        );
    }
}
