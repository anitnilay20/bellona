//! The tabletop palette and the piece pictures it loads.

use super::*;

impl Palette {
    pub(super) fn new(theme: &Theme) -> Self {
        let dark = theme.is_dark();
        let frame = shade(theme.muted, if dark { 0.06 } else { -0.05 });
        let felt = shade(theme.background, if dark { 0.03 } else { -0.035 });
        let tile = shade(felt, if dark { 0.055 } else { 0.045 });
        let base = if dark {
            shade(theme.muted, 0.12)
        } else {
            shade(theme.background, -0.01)
        };
        Self {
            shadow: hsla(0.0, 0.0, 0.0, if dark { 0.32 } else { 0.10 }),
            frame,
            frame_left: shade(frame, if dark { -0.07 } else { -0.12 }),
            frame_right: shade(frame, if dark { -0.12 } else { -0.2 }),
            felt,
            grid: theme.foreground.opacity(0.05),
            glow: hsla(0.0, 0.0, 1.0, if dark { 0.035 } else { 0.4 }),
            tile,
            tile_left: shade(tile, if dark { -0.07 } else { -0.1 }),
            tile_right: shade(tile, if dark { -0.11 } else { -0.16 }),
            edge: hsla(0.0, 0.0, 1.0, if dark { 0.10 } else { 0.7 }),
            base,
            base_side: shade(base, if dark { -0.1 } else { -0.16 }),
        }
    }
}

/// The colors of the table, from the theme.
pub(super) struct Palette {
    pub(super) shadow: Hsla,
    pub(super) frame: Hsla,
    pub(super) frame_left: Hsla,
    pub(super) frame_right: Hsla,
    pub(super) felt: Hsla,
    pub(super) grid: Hsla,
    pub(super) glow: Hsla,
    pub(super) tile: Hsla,
    pub(super) tile_left: Hsla,
    pub(super) tile_right: Hsla,
    pub(super) edge: Hsla,
    pub(super) base: Hsla,
    pub(super) base_side: Hsla,
}

/// The built-in piece for `role`, in `accent`.
pub(super) fn builtin(
    cache: &mut HashMap<String, Arc<Image>>,
    role: Role,
    accent: Hsla,
) -> Arc<Image> {
    let (name, svg) = match role {
        Role::Orchestrator => ("orchestrator", ORCHESTRATOR_SVG),
        Role::Coordinator => ("coordinator", COORDINATOR_SVG),
        Role::Worker => ("worker", WORKER_SVG),
    };
    let white = hsla(0.0, 0.0, 1.0, 1.0);
    let black = hsla(0.0, 0.0, 0.0, 1.0);
    let main = hex(accent.into());
    let key = format!("builtin:{name}:{main}");
    cache
        .entry(key)
        .or_insert_with(|| {
            let svg = svg
                .replace("{{accent_light}}", &hex(mix(accent, white, 0.4)))
                .replace("{{accent_dark}}", &hex(mix(accent, black, 0.35)))
                .replace("{{accent}}", &main);
            Arc::new(Image::from_bytes(ImageFormat::Svg, svg.into_bytes()))
        })
        .clone()
}

/// A project's own piece, read again when the file changes. `None` when it can't be read
/// or isn't an SVG.
pub(super) fn from_file(
    cache: &mut HashMap<String, Arc<Image>>,
    path: &Path,
) -> Option<Arc<Image>> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > 1_000_000 {
        return None;
    }
    let key = format!("file:{}:{:?}", path.display(), meta.modified().ok());
    if let Some(image) = cache.get(&key) {
        return Some(image.clone());
    }
    let svg = sized(&std::fs::read_to_string(path).ok()?)?;
    let image = Arc::new(Image::from_bytes(ImageFormat::Svg, svg.into_bytes()));
    cache.insert(key, image.clone());
    Some(image)
}

/// The range of `name="…"` (or `'…'`) in an SVG's opening tag, with the space before it,
/// and its value.
pub(super) fn attr(tag: &str, name: &str) -> Option<(std::ops::Range<usize>, String)> {
    let mut from = 0;
    while let Some(i) = tag[from..].find(name) {
        let start = from + i;
        from = start + name.len();
        let before = tag[..start].chars().next_back();
        if !before.is_some_and(char::is_whitespace) {
            continue;
        }
        let rest = tag[from..].trim_start();
        let Some(rest) = rest.strip_prefix('=') else {
            continue;
        };
        let rest = rest.trim_start();
        let quote = rest.chars().next().filter(|q| *q == '"' || *q == '\'')?;
        let body = &rest[1..];
        let close = body.find(quote)?;
        let value_end = tag.len() - body.len() + close + 1;
        return Some((start - 1..value_end, body[..close].to_string()));
    }
    None
}

/// The SVG with its size set to 192 px on its longer side, so it stays sharp when a piece
/// is drawn large (pictures are rasterized at their own size). `None`: not an SVG.
pub(super) fn sized(svg: &str) -> Option<String> {
    let start = svg.find("<svg")?;
    svg.rfind("</svg>")?;
    let end = start + svg[start..].find('>')?;
    let mut tag = svg[start..end].to_string();
    let number = |v: &str| v.trim().trim_end_matches("px").trim().parse::<f32>().ok();
    let view_box = attr(&tag, "viewBox").and_then(|(_, v)| {
        let n: Vec<f32> = v
            .split(|c: char| c.is_whitespace() || c == ',')
            .filter_map(|s| s.parse().ok())
            .collect();
        (n.len() == 4 && n[2] > 0.0 && n[3] > 0.0).then(|| (n[2], n[3]))
    });
    let width = attr(&tag, "width").and_then(|(_, v)| number(&v));
    let height = attr(&tag, "height").and_then(|(_, v)| number(&v));
    let (w, h) = match (view_box, width, height) {
        (Some(vb), _, _) => vb,
        (None, Some(w), Some(h)) if w > 0.0 && h > 0.0 => {
            tag.push_str(&format!(" viewBox=\"0 0 {w} {h}\""));
            (w, h)
        }
        _ => return Some(svg.to_string()),
    };
    for name in ["width", "height"] {
        if let Some((range, _)) = attr(&tag, name) {
            tag.replace_range(range, "");
        }
    }
    let scale = 192.0 / w.max(h);
    tag.push_str(&format!(
        " width=\"{:.0}\" height=\"{:.0}\"",
        w * scale,
        h * scale
    ));
    Some(format!("{}{tag}{}", &svg[..start], &svg[end..]))
}
