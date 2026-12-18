//! Address bar suggestions: what you typed, the best matching page, search-engine
//! suggestions, then matching history, bookmarks and open tabs.

use std::{collections::HashSet, time::Duration};

use crate::{library::Library, omnibox, settings::SearchEngine};

const MAX_LOCAL: usize = 6;
const MAX_REMOTE: usize = 4;
/// A local match scoring at least this is shown right under what you typed.
const TOP_HIT_SCORE: i32 = 100;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SuggestionKind {
    /// Go to the URL you typed.
    Navigate,
    /// Search for what you typed, or for an engine suggestion.
    Search,
    History,
    Bookmark,
    /// Switch to a tab that is already open (its id).
    OpenTab(usize),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Suggestion {
    pub kind: SuggestionKind,
    /// The main line: a page title or search text.
    pub title: String,
    /// What to load.
    pub url: String,
}

impl Suggestion {
    /// The secondary line: a short URL, or nothing for searches.
    pub fn detail(&self) -> String {
        match self.kind {
            SuggestionKind::Search => String::new(),
            _ => short_url(&self.url),
        }
    }
}

/// An open tab that suggestions can switch to.
pub struct OpenTab<'a> {
    pub id: usize,
    pub title: &'a str,
    pub url: &'a str,
}

/// Builds the suggestion list for `input`. `remote` are search-engine suggestions
/// fetched for the same input (may be empty).
pub fn suggest(
    input: &str,
    engine: SearchEngine,
    library: &Library,
    tabs: &[OpenTab],
    remote: &[String],
) -> Vec<Suggestion> {
    let text = input.trim();
    let Some(typed_url) = omnibox::resolve(text, engine) else {
        return Vec::new();
    };
    let typed_is_search = is_search(text, engine);
    let mut out = vec![Suggestion {
        kind: if typed_is_search {
            SuggestionKind::Search
        } else {
            SuggestionKind::Navigate
        },
        title: text.to_string(),
        url: typed_url.clone(),
    }];

    let mut local = local_matches(text, library, tabs);
    let mut seen: HashSet<String> = HashSet::from([typed_url]);
    local.retain(|(_, s)| seen.insert(s.url.clone()));

    let mut local = local.into_iter().peekable();
    let top_hit = local.next_if(|(score, _)| *score >= TOP_HIT_SCORE);
    let had_top_hit = top_hit.is_some();
    out.extend(top_hit.map(|(_, s)| s));

    let lower = text.to_lowercase();
    for query in remote
        .iter()
        .filter(|q| q.to_lowercase() != lower)
        .take(MAX_REMOTE)
    {
        if let Some(url) = omnibox::resolve(query, engine).filter(|_| is_search(query, engine)) {
            out.push(Suggestion {
                kind: SuggestionKind::Search,
                title: query.clone(),
                url,
            });
        }
    }

    let remaining = MAX_LOCAL - usize::from(had_top_hit);
    out.extend(local.map(|(_, s)| s).take(remaining));
    out
}

/// Whether the address bar would search for `text` rather than load it.
pub fn is_search(text: &str, engine: SearchEngine) -> bool {
    omnibox::resolve(text, engine).is_some_and(|u| u.starts_with(engine.query_url()))
}

/// Scores history, bookmarks and open tabs against the typed words, best first.
fn local_matches(text: &str, library: &Library, tabs: &[OpenTab]) -> Vec<(i32, Suggestion)> {
    let words: Vec<String> = text
        .to_lowercase()
        .split_whitespace()
        .map(str::to_string)
        .collect();
    if words.is_empty() {
        return Vec::new();
    }
    let mut scored: Vec<(i32, Suggestion)> = Vec::new();
    let mut push = |kind: SuggestionKind, title: &str, url: &str, bonus: i32| {
        if let Some(score) = score(&words, title, url) {
            scored.push((
                score + bonus,
                Suggestion {
                    kind,
                    title: title.to_string(),
                    url: url.to_string(),
                },
            ));
        }
    };

    for tab in tabs {
        if tab.url.starts_with("http") {
            push(SuggestionKind::OpenTab(tab.id), tab.title, tab.url, 30);
        }
    }
    for b in &library.bookmarks {
        push(SuggestionKind::Bookmark, &b.title, &b.url, 25);
    }
    for (i, h) in library.history.iter().enumerate() {
        // Recent pages rank a little higher.
        let recency = 20 - (i as i32 / 25).min(20);
        push(SuggestionKind::History, &h.title, &h.url, recency);
    }

    // Stable sort keeps tabs before bookmarks before history on equal scores, so the
    // dedupe below keeps the most useful kind for each URL.
    scored.sort_by_key(|s| std::cmp::Reverse(s.0));
    let mut seen = HashSet::new();
    scored.retain(|(_, s)| seen.insert(s.url.clone()));
    scored
}

/// `None` unless every word appears in the title or URL.
fn score(words: &[String], title: &str, url: &str) -> Option<i32> {
    let title = title.to_lowercase();
    let short = short_url(url).to_lowercase();
    let host = short.split('/').next().unwrap_or("");
    let mut total = 0;
    for (i, word) in words.iter().enumerate() {
        let in_url = short.contains(word.as_str());
        let in_title = title.contains(word.as_str());
        if !in_url && !in_title {
            return None;
        }
        total += 10;
        if i == 0 && host.starts_with(word.as_str()) {
            // "git" → github.com: the strongest signal.
            total += 100;
        } else if host.split('.').any(|part| part.starts_with(word.as_str())) {
            total += 50;
        } else if title
            .split(|c: char| !c.is_alphanumeric())
            .any(|w| w.starts_with(word.as_str()))
        {
            total += 25;
        }
    }
    // Prefer short URLs (home pages) over deep links.
    total -= (short.len() as i32 / 20).min(15);
    Some(total)
}

/// `https://www.example.com/a/` → `example.com/a`.
pub fn short_url(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let rest = rest.strip_prefix("www.").unwrap_or(rest);
    rest.trim_end_matches('/').to_string()
}

// ------------------------------------------------------------- inline completion

/// What the address field fills in after the typed text.
#[derive(Clone, Debug, PartialEq)]
pub struct Completion {
    /// The whole completed text, lowercase (`github.com`). Starts with what was typed,
    /// ignoring case.
    pub text: String,
    /// What Enter loads.
    pub url: String,
}

impl Completion {
    /// The completed text keeping the user's own casing for the typed part.
    pub fn display(&self, typed: &str) -> String {
        format!("{typed}{}", &self.text[typed.len()..])
    }
}

/// Picks the site to complete `typed` to, from history, bookmarks and open tabs.
/// Completes to a domain (`git` → `github.com`) unless a `/` was typed, then to a
/// full address. The most visited candidate wins; ties go to the shorter one.
pub fn inline_completion(typed: &str, library: &Library, tabs: &[OpenTab]) -> Option<Completion> {
    if typed.is_empty()
        || typed.contains(char::is_whitespace)
        || !typed.is_ascii()
        || typed.contains("://")
    {
        return None;
    }
    let typed_l = typed.to_ascii_lowercase();
    let full_path = typed_l.contains('/');
    let keep_www = typed_l.starts_with("www.");

    // candidate text → (weight, url)
    let mut candidates: std::collections::HashMap<String, (i32, String)> =
        std::collections::HashMap::new();
    let mut consider = |url: &str, weight: i32| {
        let Ok(parsed) = url::Url::parse(url) else {
            return;
        };
        if !matches!(parsed.scheme(), "http" | "https") {
            return;
        }
        let Some(host) = parsed.host_str() else {
            return;
        };
        let host = host.to_ascii_lowercase();
        let port = parsed.port().map(|p| format!(":{p}")).unwrap_or_default();
        let (text, target) = if full_path {
            (short_url(url).to_ascii_lowercase(), url.to_string())
        } else {
            let shown = if keep_www {
                host.clone()
            } else {
                host.strip_prefix("www.").unwrap_or(&host).to_string()
            };
            (
                format!("{shown}{port}"),
                format!("{}://{host}{port}/", parsed.scheme()),
            )
        };
        if text.len() > typed_l.len() && text.starts_with(&typed_l) {
            let entry = candidates.entry(text).or_insert((0, target));
            entry.0 += weight;
        }
    };
    for tab in tabs {
        consider(tab.url, 2);
    }
    for b in &library.bookmarks {
        consider(&b.url, 3);
    }
    for h in &library.history {
        consider(&h.url, 1);
    }
    candidates
        .into_iter()
        .max_by(|(a_text, (a_w, _)), (b_text, (b_w, _))| {
            a_w.cmp(b_w)
                .then(b_text.len().cmp(&a_text.len()))
                .then(b_text.cmp(a_text))
        })
        .map(|(text, (_, url))| Completion { text, url })
}

/// Puts the completion first in the list (Enter goes there) and drops rows that
/// would load the same page.
pub fn apply_completion(list: &mut Vec<Suggestion>, completion: &Completion, typed: &str) {
    let same = |url: &str| url.trim_end_matches('/') == completion.url.trim_end_matches('/');
    list.retain(|s| s.kind == SuggestionKind::Search || !same(&s.url));
    list.insert(
        0,
        Suggestion {
            kind: SuggestionKind::Navigate,
            title: completion.display(typed),
            url: completion.url.clone(),
        },
    );
}

// ------------------------------------------------------------ engine suggestions

/// The engine's OpenSearch suggestions endpoint for `query`.
pub fn suggestions_url(engine: SearchEngine, query: &str) -> String {
    let q: String = url::form_urlencoded::byte_serialize(query.as_bytes()).collect();
    match engine {
        SearchEngine::DuckDuckGo => format!("https://duckduckgo.com/ac/?q={q}&type=list"),
        SearchEngine::Google => {
            format!("https://suggestqueries.google.com/complete/search?client=firefox&q={q}")
        }
        SearchEngine::Bing => format!("https://api.bing.com/osjson.aspx?query={q}"),
        SearchEngine::Brave => format!("https://search.brave.com/api/suggest?q={q}"),
        SearchEngine::Ecosia => format!("https://ac.ecosia.org/autocomplete?q={q}&type=list"),
    }
}

/// Parses the OpenSearch suggestions format: `["query", ["one", "two", …], …]`.
pub fn parse_suggestions(body: &str) -> Vec<String> {
    let Ok(serde_json::Value::Array(parts)) = serde_json::from_str::<serde_json::Value>(body)
    else {
        return Vec::new();
    };
    parts
        .get(1)
        .and_then(|v| v.as_array())
        .map(|list| {
            list.iter()
                .filter_map(|s| s.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// Whether typed text may be sent to the search engine for suggestions. URLs,
/// addresses and anything resembling a secret stay local.
pub fn may_fetch_remote(text: &str, engine: SearchEngine) -> bool {
    let text = text.trim();
    text.chars().count() >= 2
        && text.len() <= 100
        && is_search(text, engine)
        && !text.contains('@')
        && !(text.len() >= 20 && !text.contains(' ')) // long single tokens: keys, tokens
}

/// Fetches engine suggestions. Blocking: call off the UI thread.
pub fn fetch_remote(engine: SearchEngine, query: &str) -> Result<Vec<String>, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(3)))
        .user_agent("gpui-browser")
        .build()
        .into();
    let body = agent
        .get(&suggestions_url(engine, query))
        .call()
        .map_err(|e| e.to_string())?
        .body_mut()
        .with_config()
        .limit(256 * 1024)
        .read_to_string()
        .map_err(|e| e.to_string())?;
    Ok(parse_suggestions(&body))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::Entry;

    fn library() -> Library {
        let mut lib = Library::in_memory();
        lib.history = vec![
            Entry::new("Rust Programming Language", "https://www.rust-lang.org/"),
            Entry::new("GitHub: Let's build from here", "https://github.com/"),
            Entry::new("gpui - Rust", "https://docs.rs/gpui/latest/gpui/"),
            Entry::new(
                "Some article about git internals",
                "https://blog.example.com/posts/2024/git-internals",
            ),
        ];
        lib.bookmarks = vec![Entry::new("GitLab", "https://gitlab.com/")];
        lib
    }

    const DDG: SearchEngine = SearchEngine::DuckDuckGo;

    #[test]
    fn typed_row_comes_first() {
        let s = suggest("git", DDG, &library(), &[], &[]);
        assert_eq!(s[0].kind, SuggestionKind::Search);
        assert_eq!(s[0].title, "git");
        let s = suggest("example.com", DDG, &library(), &[], &[]);
        assert_eq!(s[0].kind, SuggestionKind::Navigate);
        assert_eq!(s[0].url, "https://example.com");
    }

    #[test]
    fn host_prefix_is_the_top_hit() {
        let s = suggest("git", DDG, &library(), &[], &["git commands".into()]);
        // github.com and gitlab.com both match the host; github is shorter… and both
        // beat the article that only mentions git deep in its path.
        assert!(matches!(
            s[1].url.as_str(),
            "https://github.com/" | "https://gitlab.com/"
        ));
        assert_eq!(
            s[2],
            Suggestion {
                kind: SuggestionKind::Search,
                title: "git commands".into(),
                url: format!("{}git+commands", DDG.query_url())
            }
        );
        let article = s
            .iter()
            .position(|x| x.url.contains("git-internals"))
            .unwrap();
        assert!(article > 2);
    }

    #[test]
    fn all_words_must_match_and_tabs_win() {
        let tabs = [OpenTab {
            id: 7,
            title: "gpui - Rust",
            url: "https://docs.rs/gpui/latest/gpui/",
        }];
        let s = suggest("rust gpui", DDG, &library(), &tabs, &[]);
        assert_eq!(s.len(), 2);
        assert_eq!(s[1].kind, SuggestionKind::OpenTab(7));
        assert!(suggest("zzz", DDG, &library(), &[], &[]).len() == 1);
    }

    #[test]
    fn remote_suggestions() {
        assert_eq!(
            parse_suggestions(r#"["ru",["rust","ruby"]]"#),
            ["rust", "ruby"]
        );
        assert!(parse_suggestions("<html>").is_empty());
        assert!(may_fetch_remote("rust traits", DDG));
        assert!(!may_fetch_remote("github.com", DDG));
        assert!(!may_fetch_remote("me@example.com", DDG));
        assert!(!may_fetch_remote("ghp_abcdefghijklmnopqrstuvwx", DDG));
        assert!(!may_fetch_remote("r", DDG));
        assert_eq!(short_url("https://www.example.com/a/"), "example.com/a");
    }

    #[test]
    fn inline_completion_picks_most_visited_domain() {
        let mut lib = library();
        lib.history.push(Entry::new(
            "Issue",
            "https://github.com/zed-industries/zed/issues/1",
        ));
        // gitlab.com is bookmarked (weight 3): a single github visit (1) loses…
        assert_eq!(
            inline_completion("git", &lib, &[]).unwrap().text,
            "gitlab.com"
        );
        // …but four visits win.
        lib.history
            .push(Entry::new("PRs", "https://github.com/pulls"));
        lib.history
            .push(Entry::new("Explore", "https://github.com/explore"));
        let c = inline_completion("git", &lib, &[]).unwrap();
        assert_eq!(
            c,
            Completion {
                text: "github.com".into(),
                url: "https://github.com/".into()
            }
        );
        assert_eq!(c.display("GiT"), "GiThub.com");
        // A slash completes the full address.
        let c = inline_completion("github.com/zed", &lib, &[]).unwrap();
        assert_eq!(c.url, "https://github.com/zed-industries/zed/issues/1");
        // www. is skipped unless typed; ports are kept.
        assert_eq!(
            inline_completion("rust", &lib, &[]).unwrap().text,
            "rust-lang.org"
        );
        assert_eq!(
            inline_completion("www.r", &lib, &[]).unwrap().url,
            "https://www.rust-lang.org/"
        );
        lib.history
            .push(Entry::new("dev", "http://localhost:3000/app"));
        assert_eq!(
            inline_completion("loc", &lib, &[]).unwrap().url,
            "http://localhost:3000/"
        );
        // Nothing to add, or not an address.
        assert!(inline_completion("github.com", &lib, &[]).is_none());
        assert!(inline_completion("git hub", &lib, &[]).is_none());
        assert!(inline_completion("zzz", &lib, &[]).is_none());
    }

    #[test]
    fn completion_row_goes_first() {
        let lib = library();
        let c = inline_completion("Git", &lib, &[]).unwrap();
        let mut list = suggest("Git", DDG, &lib, &[], &[]);
        apply_completion(&mut list, &c, "Git");
        assert_eq!(list[0].kind, SuggestionKind::Navigate);
        assert_eq!(list[0].title, "Gitlab.com");
        assert_eq!(list[1].kind, SuggestionKind::Search);
        assert_eq!(
            list.iter()
                .filter(|s| s.url.trim_end_matches('/') == "https://gitlab.com")
                .count(),
            1
        );
    }
}
