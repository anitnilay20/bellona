//! Parser for the Netscape bookmark HTML format that every browser exports
//! (`<DT><H3>Folder</H3><DL>…<DT><A HREF="…">Title</A>…</DL>`).

use crate::library::Entry;

/// Returns bookmarks with their folder path ("A / B"). Top-level links and links in a
/// folder named `top_level_folder` get an empty folder, so they land in the bookmarks bar.
pub fn parse(html: &str, top_level_folder: &[&str]) -> Vec<Entry> {
    let mut out = Vec::new();
    let mut folders: Vec<String> = Vec::new();
    let mut pending_folder: Option<String> = None;
    let lower = html.to_ascii_lowercase();
    let mut i = 0;

    while let Some(rel) = lower[i..].find('<') {
        let start = i + rel;
        let Some(end_rel) = lower[start..].find('>') else {
            break;
        };
        let end = start + end_rel;
        let tag = &lower[start + 1..end];
        let name = tag
            .split(|c: char| c.is_whitespace() || c == '/')
            .find(|s| !s.is_empty())
            .unwrap_or("");
        let closing = tag.starts_with('/');

        match (name, closing) {
            ("h3", false) => {
                let (text, next) = text_until(html, &lower, end + 1, "</h3");
                pending_folder = Some(text);
                i = next;
                continue;
            }
            ("dl", false) => folders.push(pending_folder.take().unwrap_or_default()),
            ("dl", true) => {
                folders.pop();
            }
            ("a", false) => {
                let href = attribute(&html[start..=end], "href");
                let (title, next) = text_until(html, &lower, end + 1, "</a");
                if let Some(url) =
                    href.filter(|u| u.starts_with("http://") || u.starts_with("https://"))
                {
                    let path: Vec<&str> = folders
                        .iter()
                        .map(String::as_str)
                        .filter(|f| !f.is_empty())
                        .skip_while(|f| top_level_folder.iter().any(|t| t.eq_ignore_ascii_case(f)))
                        .collect();
                    out.push(Entry {
                        title,
                        url,
                        folder: path.join(" / "),
                    });
                }
                i = next;
                continue;
            }
            _ => {}
        }
        i = end + 1;
    }
    out
}

/// Text from `from` up to the closing tag, with entities decoded and whitespace collapsed.
fn text_until(html: &str, lower: &str, from: usize, close: &str) -> (String, usize) {
    let end = lower[from..].find(close).map_or(html.len(), |r| from + r);
    let text = decode_entities(&html[from..end]);
    (text.split_whitespace().collect::<Vec<_>>().join(" "), end)
}

fn attribute(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let at = lower.find(&format!("{name}="))? + name.len() + 1;
    let rest = &tag[at..];
    let (quote, body) = match rest.chars().next()? {
        q @ ('"' | '\'') => (q, &rest[1..]),
        _ => (' ', rest),
    };
    let value = body
        .split(|c| c == quote || (quote == ' ' && c == '>'))
        .next()?;
    Some(decode_entities(value))
}

fn decode_entities(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_folders_and_links() {
        let html = r#"<!DOCTYPE NETSCAPE-Bookmark-file-1>
<DL><p>
  <DT><H3 PERSONAL_TOOLBAR_FOLDER="true">Favorites</H3>
  <DL><p>
    <DT><A HREF="https://a.test/">A &amp; B</A>
    <DT><H3>Work</H3>
    <DL><p><DT><A HREF="https://w.test/x?y=1&amp;z=2">Wiki</A></DL><p>
  </DL><p>
  <DT><A HREF="https://top.test">Top</A>
  <DT><A HREF="javascript:alert(1)">Bookmarklet</A>
</DL>"#;
        let entries = parse(html, &["Favorites"]);
        assert_eq!(entries.len(), 3);
        assert_eq!(
            entries[0],
            Entry {
                title: "A & B".into(),
                url: "https://a.test/".into(),
                folder: "".into()
            }
        );
        assert_eq!(entries[1].url, "https://w.test/x?y=1&z=2");
        assert_eq!(entries[1].folder, "Work");
        assert_eq!(entries[2].folder, "");
    }
}
