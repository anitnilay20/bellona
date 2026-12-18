//! Reading Safari's bookmarks, history and cookies.
//!
//! Two sources:
//! - Safari's own files in `~/Library`. macOS protects them, so the app (or the
//!   terminal that launched it) needs Full Disk Access.
//! - The zip from Safari's File ▸ Export Browsing Data to File… (bookmarks and history,
//!   no cookies), or a Bookmarks.html / History.json from it. No special access needed.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use plist::Value;

use super::{ImportData, ImportError, ImportSelection, ImportedCookie, binarycookies, netscape};
use crate::library::Entry;

/// Most history entries read from any source.
pub const HISTORY_LIMIT: usize = 1000;

/// Folder names browsers use for the bookmarks bar in exported HTML.
const BAR_FOLDERS: &[&str] = &["Favorites", "Favourites", "BookmarksBar", "Bookmarks Bar"];

fn home() -> PathBuf {
    dirs::home_dir().unwrap_or_default()
}

pub fn bookmarks_path() -> PathBuf {
    home().join("Library/Safari/Bookmarks.plist")
}

pub fn history_path() -> PathBuf {
    home().join("Library/Safari/History.db")
}

/// Sandboxed Safari keeps cookies in its container; older versions used `~/Library/Cookies`.
pub fn cookie_paths() -> [PathBuf; 2] {
    [
        home()
            .join("Library/Containers/com.apple.Safari/Data/Library/Cookies/Cookies.binarycookies"),
        home().join("Library/Cookies/Cookies.binarycookies"),
    ]
}

/// Whether Safari's files can be read right now (i.e. Full Disk Access is granted).
pub fn has_full_disk_access() -> bool {
    std::fs::File::open(bookmarks_path()).is_ok()
        || std::fs::read_dir(home().join("Library/Safari")).is_ok()
}

/// Reads the selected parts from Safari's own files.
pub fn read_installed(selection: ImportSelection) -> ImportData {
    ImportData {
        bookmarks: selection
            .bookmarks
            .then(|| read_bookmarks_plist(&bookmarks_path())),
        history: selection
            .history
            .then(|| read_history_db(&history_path(), HISTORY_LIMIT)),
        cookies: selection.cookies.then(read_installed_cookies),
    }
}

// --- Bookmarks.plist ---------------------------------------------------------------

pub fn read_bookmarks_plist(path: &Path) -> Result<Vec<Entry>, ImportError> {
    let bytes = super::read_file(path)?;
    let root = Value::from_reader(std::io::Cursor::new(bytes))
        .map_err(|e| ImportError::invalid(path, e))?;
    let mut out = Vec::new();
    walk_bookmarks(&root, &mut Vec::new(), true, &mut out);
    Ok(out)
}

fn walk_bookmarks(node: &Value, folders: &mut Vec<String>, top: bool, out: &mut Vec<Entry>) {
    let Some(dict) = node.as_dictionary() else {
        return;
    };
    let kind = dict
        .get("WebBookmarkType")
        .and_then(Value::as_string)
        .unwrap_or("");
    match kind {
        "WebBookmarkTypeLeaf" => {
            let Some(url) = dict.get("URLString").and_then(Value::as_string) else {
                return;
            };
            if !(url.starts_with("http://") || url.starts_with("https://")) {
                return;
            }
            let title = dict
                .get("URIDictionary")
                .and_then(Value::as_dictionary)
                .and_then(|d| d.get("title"))
                .and_then(Value::as_string)
                .unwrap_or("");
            out.push(Entry {
                title: title.to_string(),
                url: url.to_string(),
                folder: folders.join(" / "),
            });
        }
        "WebBookmarkTypeList" => {
            let title = dict.get("Title").and_then(Value::as_string).unwrap_or("");
            // The root list has no title; its special children are renamed or flattened.
            let name = if top && folders.is_empty() && title.is_empty() {
                None
            } else if top {
                match title {
                    "BookmarksBar" => None,
                    "BookmarksMenu" => Some("Bookmarks Menu".to_string()),
                    "com.apple.ReadingList" => Some("Reading List".to_string()),
                    other => Some(other.to_string()),
                }
            } else {
                Some(title.to_string())
            };
            let pushed = name.is_some();
            if let Some(name) = name {
                folders.push(name);
            }
            if let Some(children) = dict.get("Children").and_then(Value::as_array) {
                let child_top = top && !pushed && title.is_empty();
                for child in children {
                    walk_bookmarks(child, folders, child_top, out);
                }
            }
            if pushed {
                folders.pop();
            }
        }
        // "WebBookmarkTypeProxy" is the History entry in the sidebar; nothing to import.
        _ => {}
    }
}

// --- History.db --------------------------------------------------------------------

/// Reads history, most recent first. Safari keeps the database open in WAL mode, so the
/// database and its `-wal`/`-shm` files are copied to a temporary folder first.
pub fn read_history_db(path: &Path, limit: usize) -> Result<Vec<Entry>, ImportError> {
    let temp = TempDir::new().map_err(|e| ImportError::invalid(path, e))?;
    let copy = temp.0.join("History.db");
    std::fs::copy(path, &copy).map_err(|e| ImportError::io(path, e))?;
    for suffix in ["-wal", "-shm"] {
        let side = PathBuf::from(format!("{}{suffix}", path.display()));
        if side.exists() {
            let _ = std::fs::copy(&side, temp.0.join(format!("History.db{suffix}")));
        }
    }
    query_history(&copy, limit).map_err(|e| ImportError::invalid(path, e))
}

fn query_history(db: &Path, limit: usize) -> rusqlite::Result<Vec<Entry>> {
    let conn = rusqlite::Connection::open(db)?;
    // SQLite returns the bare `v.title` column from the row that has MAX(visit_time).
    let mut stmt = conn.prepare(
        "SELECT i.url, v.title, MAX(v.visit_time) AS last
         FROM history_items i JOIN history_visits v ON v.history_item = i.id
         GROUP BY i.id ORDER BY last DESC LIMIT ?1",
    )?;
    let rows = stmt.query_map([limit as i64 * 2], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, Option<String>>(1)?.unwrap_or_default(),
        ))
    })?;
    let mut out = Vec::new();
    for row in rows {
        let (url, title) = row?;
        if url.starts_with("http://") || url.starts_with("https://") {
            out.push(Entry::new(title, url));
        }
        if out.len() >= limit {
            break;
        }
    }
    Ok(out)
}

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> std::io::Result<Self> {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "gpui-browser-import-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir)?;
        Ok(Self(dir))
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

// --- Cookies -----------------------------------------------------------------------

fn read_installed_cookies() -> Result<Vec<ImportedCookie>, ImportError> {
    let [container, legacy] = cookie_paths();
    match read_cookies(&container) {
        Err(ImportError::NotFound(_)) => read_cookies(&legacy),
        other => other,
    }
}

/// Reads cookies that haven't expired.
pub fn read_cookies(path: &Path) -> Result<Vec<ImportedCookie>, ImportError> {
    let bytes = super::read_file(path)?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64();
    let cookies = binarycookies::parse(&bytes).map_err(|e| ImportError::invalid(path, e))?;
    Ok(cookies
        .into_iter()
        .filter(|c| c.expires > now && !c.name.is_empty())
        .collect())
}

// --- Export file -------------------------------------------------------------------

/// Reads a Safari export: the zip, an unzipped export folder, a Bookmarks.html or a
/// History.json. Parts the file doesn't contain are left as `None`.
pub fn read_export(path: &Path) -> Result<ImportData, ImportError> {
    let mut data = ImportData::default();
    let mut add = |name: &str, contents: Vec<u8>| {
        let lower = name.to_ascii_lowercase();
        if lower.ends_with(".html") || lower.ends_with(".htm") {
            let html = String::from_utf8_lossy(&contents);
            data.bookmarks = Some(Ok(netscape::parse(&html, BAR_FOLDERS)));
        } else if lower.ends_with("history.json") {
            data.history = Some(
                parse_history_json(&contents).map_err(|e| ImportError::invalid(Path::new(name), e)),
            );
        }
    };

    if path.is_dir() {
        for name in ["Bookmarks.html", "History.json"] {
            let file = path.join(name);
            if file.exists() {
                add(name, super::read_file(&file)?);
            }
        }
    } else if path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("zip"))
    {
        let file = std::fs::File::open(path).map_err(|e| ImportError::io(path, e))?;
        let mut zip = zip::ZipArchive::new(file).map_err(|e| ImportError::invalid(path, e))?;
        for i in 0..zip.len() {
            let mut entry = zip.by_index(i).map_err(|e| ImportError::invalid(path, e))?;
            let name = entry
                .name()
                .map_err(|e| ImportError::invalid(path, e))?
                .to_string();
            let base = name
                .rsplit('/')
                .next()
                .unwrap_or(&name)
                .to_ascii_lowercase();
            if base == "bookmarks.html" || base == "history.json" {
                let mut contents = Vec::new();
                (&mut entry)
                    .take(512 * 1024 * 1024)
                    .read_to_end(&mut contents)
                    .map_err(|e| ImportError::invalid(path, e))?;
                add(&base, contents);
            }
        }
    } else {
        add(&path.to_string_lossy(), super::read_file(path)?);
    }

    if data.bookmarks.is_none() && data.history.is_none() {
        return Err(ImportError::invalid(
            path,
            "no Bookmarks.html or History.json found",
        ));
    }
    Ok(data)
}

/// Safari's History.json: `{"history": [{"url", "title", "time_usec", …}]}`, possibly
/// unsorted. Returns most recent first.
pub fn parse_history_json(bytes: &[u8]) -> Result<Vec<Entry>, String> {
    let value: serde_json::Value = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
    let items = value
        .get("history")
        .and_then(|h| h.as_array())
        .or_else(|| value.as_array())
        .ok_or("missing \"history\" list")?;
    let mut visits: Vec<(i64, Entry)> = items
        .iter()
        .filter_map(|item| {
            let url = item.get("url")?.as_str()?;
            if !(url.starts_with("http://") || url.starts_with("https://")) {
                return None;
            }
            let title = item.get("title").and_then(|t| t.as_str()).unwrap_or("");
            let time = item.get("time_usec").and_then(|t| t.as_i64()).unwrap_or(0);
            Some((time, Entry::new(title, url)))
        })
        .collect();
    visits.sort_by_key(|v| std::cmp::Reverse(v.0));
    let mut seen = std::collections::HashSet::new();
    Ok(visits
        .into_iter()
        .map(|(_, e)| e)
        .filter(|e| seen.insert(e.url.clone()))
        .take(HISTORY_LIMIT)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use plist::Dictionary;

    fn leaf(title: &str, url: &str) -> Value {
        let mut uri = Dictionary::new();
        uri.insert("title".into(), title.into());
        let mut d = Dictionary::new();
        d.insert("WebBookmarkType".into(), "WebBookmarkTypeLeaf".into());
        d.insert("URLString".into(), url.into());
        d.insert("URIDictionary".into(), uri.into());
        d.into()
    }

    fn list(title: &str, children: Vec<Value>) -> Value {
        let mut d = Dictionary::new();
        d.insert("WebBookmarkType".into(), "WebBookmarkTypeList".into());
        d.insert("Title".into(), title.into());
        d.insert("Children".into(), Value::Array(children));
        d.into()
    }

    #[test]
    fn reads_bookmarks_plist() {
        let mut proxy = Dictionary::new();
        proxy.insert("WebBookmarkType".into(), "WebBookmarkTypeProxy".into());
        proxy.insert("Title".into(), "History".into());
        let root = list(
            "",
            vec![
                proxy.into(),
                list(
                    "BookmarksBar",
                    vec![
                        leaf("Bar", "https://bar.test/"),
                        list("Dev", vec![leaf("Docs", "https://docs.test/")]),
                    ],
                ),
                list(
                    "BookmarksMenu",
                    vec![
                        leaf("Menu", "https://menu.test/"),
                        leaf("JS", "javascript:void(0)"),
                    ],
                ),
                list(
                    "com.apple.ReadingList",
                    vec![leaf("Later", "https://later.test/")],
                ),
            ],
        );
        let temp = TempDir::new().unwrap();
        let path = temp.0.join("Bookmarks.plist");
        root.to_file_binary(&path).unwrap();

        let entries = read_bookmarks_plist(&path).unwrap();
        let summary: Vec<(&str, &str)> = entries
            .iter()
            .map(|e| (e.url.as_str(), e.folder.as_str()))
            .collect();
        assert_eq!(
            summary,
            [
                ("https://bar.test/", ""),
                ("https://docs.test/", "Dev"),
                ("https://menu.test/", "Bookmarks Menu"),
                ("https://later.test/", "Reading List"),
            ]
        );
        assert_eq!(entries[0].title, "Bar");
    }

    #[test]
    fn reads_history_db() {
        let temp = TempDir::new().unwrap();
        let path = temp.0.join("History.db");
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             CREATE TABLE history_items (id INTEGER PRIMARY KEY, url TEXT NOT NULL UNIQUE);
             CREATE TABLE history_visits (id INTEGER PRIMARY KEY, history_item INTEGER, visit_time REAL, title TEXT);
             INSERT INTO history_items VALUES (1, 'https://old.test/'), (2, 'https://new.test/'), (3, 'file:///etc/hosts');
             INSERT INTO history_visits VALUES (1, 1, 100.0, 'Old'), (2, 2, 300.0, 'New title'), (3, 2, 200.0, 'Stale'), (4, 3, 400.0, 'Local');",
        )
        .unwrap();
        // Keep the connection open so recent writes may still be in the -wal file.
        let entries = read_history_db(&path, 10).unwrap();
        drop(conn);
        assert_eq!(
            entries,
            [
                Entry::new("New title", "https://new.test/"),
                Entry::new("Old", "https://old.test/")
            ]
        );
    }

    #[test]
    fn reads_cookies_and_drops_expired() {
        let temp = TempDir::new().unwrap();
        let path = temp.0.join("Cookies.binarycookies");
        let cookie = |name: &str, expires: f64| ImportedCookie {
            name: name.into(),
            value: "v".into(),
            domain: ".example.com".into(),
            path: "/".into(),
            expires,
            secure: true,
            http_only: false,
        };
        std::fs::write(
            &path,
            binarycookies::encode(&[cookie("live", 4_000_000_000.0), cookie("dead", 1_000.0)]),
        )
        .unwrap();
        let cookies = read_cookies(&path).unwrap();
        assert_eq!(cookies.len(), 1);
        assert_eq!(cookies[0].name, "live");
    }

    #[test]
    fn reads_export_zip() {
        use std::io::Write;
        let temp = TempDir::new().unwrap();
        let path = temp.0.join("Safari Export.zip");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
        let opts = zip::write::SimpleFileOptions::default();
        zip.start_file("Safari Export/Bookmarks.html", opts)
            .unwrap();
        zip.write_all(br#"<DL><DT><H3>Favorites</H3><DL><DT><A HREF="https://fav.test/">Fav</A></DL><DT><H3>Bookmarks Menu</H3><DL><DT><A HREF="https://m.test/">M</A></DL></DL>"#).unwrap();
        zip.start_file("Safari Export/History.json", opts).unwrap();
        zip.write_all(
            br#"{"metadata":{"browser_name":"Safari"},"history":[
            {"url":"https://a.test/","title":"A","time_usec":1},
            {"url":"https://b.test/","title":"B","time_usec":3},
            {"url":"https://a.test/","title":"A2","time_usec":2}]}"#,
        )
        .unwrap();
        zip.finish().unwrap();

        let data = read_export(&path).unwrap();
        let bookmarks = data.bookmarks.unwrap().unwrap();
        assert_eq!(bookmarks[0].folder, "");
        assert_eq!(bookmarks[1].folder, "Bookmarks Menu");
        let history = data.history.unwrap().unwrap();
        assert_eq!(
            history,
            [
                Entry::new("B", "https://b.test/"),
                Entry::new("A2", "https://a.test/")
            ]
        );
        assert!(data.cookies.is_none());
    }

    #[test]
    fn permission_denied_maps_to_full_disk_access() {
        let err = ImportError::io(
            Path::new("/x"),
            std::io::Error::from(std::io::ErrorKind::PermissionDenied),
        );
        assert!(err.needs_full_disk_access());
    }
}
