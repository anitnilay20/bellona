//! Converts Adblock Plus / EasyList filter syntax into WebKit content blocker rules
//! (the JSON that `WKContentRuleListStore` compiles).
//!
//! WebKit's engine is a compiled DFA: it is fast, but it only understands a small
//! regex dialect (no alternation, no `{n}`), and one invalid rule fails the whole list.
//! So anything that can't be expressed exactly is skipped rather than approximated
//! loosely: scriptlets, procedural cosmetic filters, regex rules, `$redirect`, `$csp`…

use std::collections::BTreeMap;

use serde_json::{Value, json};

/// WebKit refuses lists above 150,000 rules; stay a little under.
pub const MAX_RULES: usize = 145_000;

/// Generic cosmetic selectors are batched into one rule per this many.
const SELECTORS_PER_RULE: usize = 64;

const ALL_RESOURCE_TYPES: &[&str] = &[
    "document",
    "image",
    "style-sheet",
    "script",
    "font",
    "raw",
    "svg-document",
    "media",
    "popup",
];

#[derive(Debug, Default)]
pub struct Conversion {
    /// Ordered: blocking rules, element hiding, then exceptions (which must come last,
    /// because `ignore-previous-rules` only affects rules before it).
    pub rules: Vec<Value>,
    pub network: usize,
    pub cosmetic: usize,
    pub exceptions: usize,
    pub skipped: usize,
}

impl Conversion {
    pub fn to_json(&self) -> String {
        serde_json::to_string(&self.rules).unwrap()
    }
}

/// Converts filter list text. With `cosmetic` false, element-hiding rules are left out
/// (used as a fallback when WebKit rejects a CSS selector).
pub fn convert(text: &str, cosmetic: bool) -> Conversion {
    let mut out = Conversion::default();
    let mut block = Vec::new();
    let mut exceptions = Vec::new();
    let mut generic_selectors: Vec<String> = Vec::new();
    // Domain list (sorted, joined) → selectors, so sites with many rules share one.
    let mut site_selectors: BTreeMap<Vec<String>, Vec<String>> = BTreeMap::new();

    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('!') || line.starts_with('[') {
            continue;
        }
        if let Some((domains, selector)) = split_cosmetic(line) {
            if !cosmetic {
                continue;
            }
            match cosmetic_rule(domains, selector) {
                Some(None) => generic_selectors.push(selector.to_string()),
                Some(Some(domains)) => site_selectors
                    .entry(domains)
                    .or_default()
                    .push(selector.to_string()),
                None => out.skipped += 1,
            }
            continue;
        }
        if is_unsupported_cosmetic(line) {
            out.skipped += 1;
            continue;
        }
        match network_rule(line) {
            Some(rule) if rule.exception => exceptions.push(rule.json),
            Some(rule) => block.push(rule.json),
            None => out.skipped += 1,
        }
    }

    out.network = block.len();
    out.exceptions = exceptions.len();
    out.cosmetic = generic_selectors.len() + site_selectors.values().map(Vec::len).sum::<usize>();
    let mut css = Vec::new();
    for chunk in generic_selectors.chunks(SELECTORS_PER_RULE) {
        css.push(hide_rule(&chunk.join(", "), None));
    }
    for (domains, selectors) in site_selectors {
        for chunk in selectors.chunks(SELECTORS_PER_RULE) {
            css.push(hide_rule(&chunk.join(", "), Some(&domains)));
        }
    }

    let room = MAX_RULES.saturating_sub(block.len() + exceptions.len());
    if css.len() > room {
        out.skipped += css.len() - room;
        css.truncate(room);
    }
    block.truncate(MAX_RULES.saturating_sub(exceptions.len()));
    out.rules = block;
    out.rules.extend(css);
    out.rules.extend(exceptions);
    out
}

/// Rules that turn blocking off on these sites. Append them after everything else.
pub fn allowlist_rules(domains: &[String]) -> Vec<Value> {
    domains
        .iter()
        .filter_map(|d| clean_domain(d))
        .map(|d| json!({"trigger": {"url-filter": ".*", "if-domain": [format!("*{d}")]}, "action": {"type": "ignore-previous-rules"}}))
        .collect()
}

// ---------------------------------------------------------------------- cosmetic

/// Splits `domains##selector`. Returns `None` for lines that aren't plain element hiding.
fn split_cosmetic(line: &str) -> Option<(&str, &str)> {
    let at = line.find("##")?;
    let (domains, selector) = (&line[..at], &line[at + 2..]);
    // `##+js(...)` is a uBlock scriptlet, `##^` is HTML filtering.
    if selector.starts_with('+') || selector.starts_with('^') {
        return Some((domains, ""));
    }
    Some((domains, selector))
}

fn is_unsupported_cosmetic(line: &str) -> bool {
    ["#@#", "#?#", "#$#", "#%#", "#@$#", "#@?#", "$$", "#$?#"]
        .iter()
        .any(|m| line.contains(m))
}

/// `Some(None)` for a generic selector, `Some(Some(domains))` for site-specific ones,
/// `None` to skip.
fn cosmetic_rule(domains: &str, selector: &str) -> Option<Option<Vec<String>>> {
    if !selector_supported(selector) {
        return None;
    }
    if domains.is_empty() {
        return Some(None);
    }
    let mut include = Vec::new();
    for d in domains.split(',') {
        let d = d.trim();
        if d.starts_with('~') {
            // Exclusions need `unless-domain`, which can't be combined with
            // `if-domain`; skipping is safer than hiding on the excluded site.
            return None;
        }
        include.push(format!("*{}", clean_domain(d)?));
    }
    include.sort();
    include.dedup();
    Some(Some(include))
}

fn selector_supported(selector: &str) -> bool {
    const UNSUPPORTED: &[&str] = &[
        ":-abp-",
        ":has-text",
        ":contains",
        ":xpath",
        ":matches-",
        ":upward",
        ":remove",
        ":style",
        ":min-text-length",
        ":watch-attr",
        ":others",
        ":if",
        ":nth-ancestor",
        ":has(",
        ":is(",
        ":where(",
        ":not(:",
        "{",
        "}",
        "\\",
    ];
    !selector.is_empty() && selector.is_ascii() && !UNSUPPORTED.iter().any(|u| selector.contains(u))
}

fn hide_rule(selector: &str, domains: Option<&[String]>) -> Value {
    let mut trigger = json!({"url-filter": ".*"});
    if let Some(domains) = domains {
        trigger["if-domain"] = json!(domains);
    }
    json!({"trigger": trigger, "action": {"type": "css-display-none", "selector": selector}})
}

// ----------------------------------------------------------------------- network

struct NetworkRule {
    exception: bool,
    json: Value,
}

fn network_rule(line: &str) -> Option<NetworkRule> {
    let (exception, body) = match line.strip_prefix("@@") {
        Some(rest) => (true, rest),
        None => (false, line),
    };
    let (pattern, options) = split_options(body);
    if pattern.len() > 2 && pattern.starts_with('/') && pattern.ends_with('/') {
        return None; // regex rule
    }

    let mut trigger = serde_json::Map::new();
    let mut types: Vec<&str> = Vec::new();
    let mut negated_types: Vec<&str> = Vec::new();
    let mut whole_document = false;

    for opt in options
        .map(|o| o.split(',').collect::<Vec<_>>())
        .unwrap_or_default()
    {
        let opt = opt.trim();
        let (negated, name) = match opt.strip_prefix('~') {
            Some(n) => (true, n),
            None => (false, opt),
        };
        match name {
            "third-party" | "3p" => {
                let kind = if negated {
                    "first-party"
                } else {
                    "third-party"
                };
                trigger.insert("load-type".into(), json!([kind]));
            }
            "first-party" | "1p" => {
                let kind = if negated {
                    "third-party"
                } else {
                    "first-party"
                };
                trigger.insert("load-type".into(), json!([kind]));
            }
            "match-case" => {
                trigger.insert("url-filter-is-case-sensitive".into(), json!(true));
            }
            "important" | "all" => {}
            "document" | "doc" if exception && !negated => whole_document = true,
            _ if name.starts_with("domain=") => {
                let (include, exclude) = parse_domains(&name["domain=".len()..])?;
                match (include.is_empty(), exclude.is_empty()) {
                    (false, true) => trigger.insert("if-domain".into(), json!(include)),
                    (true, false) => trigger.insert("unless-domain".into(), json!(exclude)),
                    _ => return None,
                };
            }
            _ => {
                let mapped = resource_type(name)?;
                if negated {
                    negated_types.push(mapped);
                } else {
                    types.push(mapped);
                }
            }
        }
    }

    if whole_document {
        // `@@||example.com^$document`: turn everything off on that site.
        let host = pattern
            .trim_start_matches("||")
            .trim_end_matches('^')
            .trim_end_matches('/');
        let host = clean_domain(host)?;
        return Some(NetworkRule {
            exception: true,
            json: json!({"trigger": {"url-filter": ".*", "if-domain": [format!("*{host}")]}, "action": {"type": "ignore-previous-rules"}}),
        });
    }

    if !negated_types.is_empty() {
        if !types.is_empty() {
            return None;
        }
        types = ALL_RESOURCE_TYPES
            .iter()
            .copied()
            .filter(|t| !negated_types.contains(t))
            .collect();
    }
    if !types.is_empty() {
        types.sort();
        types.dedup();
        trigger.insert("resource-type".into(), json!(types));
    }

    let filter = url_filter(pattern)?;
    let constrained = trigger.contains_key("if-domain") || trigger.contains_key("resource-type");
    if filter == ".*" && !constrained {
        return None; // would match every request
    }
    trigger.insert("url-filter".into(), json!(filter));
    let action = if exception {
        "ignore-previous-rules"
    } else {
        "block"
    };
    Some(NetworkRule {
        exception,
        json: json!({"trigger": trigger, "action": {"type": action}}),
    })
}

/// Splits `pattern$options`. A `$` only starts options if what follows looks like them.
fn split_options(body: &str) -> (&str, Option<&str>) {
    if let Some(at) = body.rfind('$') {
        let opts = &body[at + 1..];
        let looks_like_options = !opts.is_empty()
            && opts
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "~,=|._-*".contains(c));
        if looks_like_options {
            return (&body[..at], Some(opts));
        }
    }
    (body, None)
}

fn parse_domains(list: &str) -> Option<(Vec<String>, Vec<String>)> {
    let (mut include, mut exclude) = (Vec::new(), Vec::new());
    for d in list.split('|') {
        match d.strip_prefix('~') {
            Some(d) => exclude.push(format!("*{}", clean_domain(d)?)),
            None => include.push(format!("*{}", clean_domain(d)?)),
        }
    }
    Some((include, exclude))
}

fn resource_type(option: &str) -> Option<&'static str> {
    Some(match option {
        "script" => "script",
        "image" => "image",
        "stylesheet" | "css" => "style-sheet",
        "font" => "font",
        "media" => "media",
        "subdocument" | "frame" => "document",
        "popup" => "popup",
        "xmlhttprequest" | "xhr" | "websocket" | "ping" | "beacon" | "other" | "object" => "raw",
        _ => return None, // $csp, $redirect, $removeparam, $elemhide, …
    })
}

/// Lowercase ASCII host, or `None` if it isn't one WebKit accepts.
fn clean_domain(d: &str) -> Option<String> {
    let d = d
        .trim()
        .trim_start_matches("*.")
        .trim_start_matches('.')
        .to_ascii_lowercase();
    let valid = !d.is_empty()
        && d.contains('.')
        && d.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
        && !d.ends_with('.');
    valid.then_some(d)
}

/// Translates an ABP pattern into WebKit's regex dialect.
fn url_filter(pattern: &str) -> Option<String> {
    if !pattern.is_ascii() || pattern.contains(char::is_whitespace) {
        return None;
    }
    let mut out = String::new();
    let mut rest = pattern;
    let host_anchor = rest.starts_with("||");
    if host_anchor {
        out.push_str("^[^:]+://+([^:/]+\\.)?");
        rest = &rest[2..];
    } else if let Some(r) = rest.strip_prefix('|') {
        out.push('^');
        rest = r;
    }
    let end_anchor = rest.ends_with('|') && !rest.ends_with("\\|");
    if end_anchor {
        rest = &rest[..rest.len() - 1];
    }

    let chars: Vec<char> = rest.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        let last = i + 1 == chars.len();
        match c {
            '*' => out.push_str(".*"),
            '^' if last => {
                // A separator or the end of the URL. Right after a bare host the URL
                // always continues with `/` or `:port`, so that can be exact.
                if host_anchor && !chars[..i].contains(&'/') {
                    out.push_str("[/:]");
                }
            }
            '^' => out.push_str("[^a-zA-Z0-9_.%-]"),
            '.' | '+' | '?' | '(' | ')' | '[' | ']' | '{' | '}' | '\\' | '$' | '|' => {
                out.push('\\');
                out.push(c);
            }
            _ => out.push(c),
        }
    }
    if end_anchor {
        out.push('$');
    }
    while out.ends_with(".*") && out.len() > 2 {
        out.truncate(out.len() - 2);
    }
    if out.is_empty() || out == "^" {
        out = ".*".into();
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(line: &str) -> Value {
        let c = convert(line, true);
        assert_eq!(c.rules.len(), 1, "{line} → {:?}", c.rules);
        c.rules[0].clone()
    }

    #[test]
    fn host_rules() {
        let r = one("||doubleclick.net^");
        assert_eq!(
            r["trigger"]["url-filter"],
            "^[^:]+://+([^:/]+\\.)?doubleclick\\.net[/:]"
        );
        assert_eq!(r["action"]["type"], "block");
        let r = one("||ads.example.com/banner/*.gif|$image,third-party");
        assert_eq!(
            r["trigger"]["url-filter"],
            "^[^:]+://+([^:/]+\\.)?ads\\.example\\.com/banner/.*\\.gif$"
        );
        assert_eq!(r["trigger"]["resource-type"], json!(["image"]));
        assert_eq!(r["trigger"]["load-type"], json!(["third-party"]));
    }

    #[test]
    fn plain_and_anchored_patterns() {
        assert_eq!(one("/adframe.")["trigger"]["url-filter"], "/adframe\\.");
        assert_eq!(
            one("|https://x.test/ad^")["trigger"]["url-filter"],
            "^https://x\\.test/ad"
        );
        assert_eq!(
            one("-ad-300x250^ad")["trigger"]["url-filter"],
            "-ad-300x250[^a-zA-Z0-9_.%-]ad"
        );
    }

    #[test]
    fn domains_and_types() {
        let r = one("||cdn.test/ads.js$script,domain=a.com|b.org");
        assert_eq!(r["trigger"]["if-domain"], json!(["*a.com", "*b.org"]));
        let r = one("||cdn.test/ads.js$~script");
        assert!(
            !r["trigger"]["resource-type"]
                .as_array()
                .unwrap()
                .contains(&json!("script"))
        );
        assert!(
            convert("||x.test^$domain=a.com|~b.a.com", true)
                .rules
                .is_empty()
        );
    }

    #[test]
    fn exceptions_go_last() {
        let c = convert("@@||good.test/ads.js\n||ads.test^\n##.ad-banner", true);
        assert_eq!(c.rules.len(), 3);
        assert_eq!(c.rules[0]["action"]["type"], "block");
        assert_eq!(c.rules[1]["action"]["type"], "css-display-none");
        assert_eq!(c.rules[2]["action"]["type"], "ignore-previous-rules");
        let r = one("@@||trusted.test^$document");
        assert_eq!(r["trigger"]["if-domain"], json!(["*trusted.test"]));
    }

    #[test]
    fn cosmetic_rules() {
        let c = convert(
            "##.ad\n###sponsor\nexample.com,news.test##.promo\nexample.com##.box",
            true,
        );
        assert_eq!(c.rules[0]["action"]["selector"], ".ad, #sponsor");
        let site = &c.rules[1];
        assert_eq!(site["trigger"]["if-domain"], json!(["*example.com"]));
        assert_eq!(site["action"]["selector"], ".box");
        assert_eq!(
            c.rules[2]["trigger"]["if-domain"],
            json!(["*example.com", "*news.test"])
        );
        assert!(convert("##.ad", false).rules.is_empty());
    }

    #[test]
    fn skips_what_webkit_cannot_do() {
        let lines = [
            "! comment",
            "[Adblock Plus 2.0]",
            "example.com##+js(set-constant, x, 1)",
            "example.com#?#div:-abp-has(.ad)",
            "example.com##div:has-text(Sponsored)",
            "example.com#@#.ad",
            "/banner\\d+/$image",
            "||x.test^$redirect=noopjs",
            "||x.test^$csp=script-src 'self'",
            "*",
            "~a.com##.ad",
        ];
        let c = convert(&lines.join("\n"), true);
        assert!(c.rules.is_empty(), "{:?}", c.rules);
    }

    #[test]
    fn allowlist() {
        let rules = allowlist_rules(&["Example.com".into(), "bad domain".into()]);
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0]["trigger"]["if-domain"], json!(["*example.com"]));
    }
}
