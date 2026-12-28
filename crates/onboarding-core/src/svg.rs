//! Unit icons: checks an SVG before it becomes a board piece (uploaded or restyled), and
//! the restyle prompt.

use std::path::Path;

/// The largest icon Bellona accepts.
pub const MAX_BYTES: usize = 64 * 1024;

/// Why an SVG can't be a piece, in words for the Units step.
pub fn validate(svg: &str) -> Result<(), String> {
    if svg.len() > MAX_BYTES {
        return Err(format!(
            "It's {} KB; pieces must be under {} KB.",
            svg.len() / 1024,
            MAX_BYTES / 1024
        ));
    }
    let lower = svg.to_ascii_lowercase();
    let Some(start) = lower.find("<svg") else {
        return Err("That file isn't an SVG.".into());
    };
    if !lower.contains("</svg>") {
        return Err("The SVG isn't complete (no closing </svg>).".into());
    }
    if lower.contains("<script") {
        return Err("The SVG has a script in it; pieces can't run code.".into());
    }
    if lower.contains("<foreignobject") {
        return Err("The SVG embeds HTML (foreignObject); pieces are plain drawings.".into());
    }
    if has_event_attribute(&lower) {
        return Err("The SVG has event handlers (onload, onclick…); pieces can't run code.".into());
    }
    if has_external_ref(&lower) {
        return Err(
            "The SVG loads something from outside the file; pieces must be self-contained.".into(),
        );
    }
    let tag_end = start + lower[start..].find('>').unwrap_or(0);
    let tag = &lower[start..tag_end];
    let sized = tag.contains("viewbox") || (tag.contains(" width") && tag.contains(" height"));
    if !sized {
        return Err("The SVG has no viewBox, so it can't be scaled.".into());
    }
    Ok(())
}

fn has_event_attribute(lower: &str) -> bool {
    let bytes = lower.as_bytes();
    lower.match_indices(" on").any(|(i, _)| {
        let rest = &bytes[i + 3..];
        let name_len = rest.iter().take_while(|b| b.is_ascii_alphabetic()).count();
        name_len > 0
            && rest[name_len..]
                .iter()
                .find(|b| !b.is_ascii_whitespace())
                .is_some_and(|b| *b == b'=')
    })
}

fn has_external_ref(lower: &str) -> bool {
    ["href=\"", "href='", "url(\"", "url('", "url("]
        .iter()
        .any(|needle| {
            lower.match_indices(needle).any(|(i, _)| {
                let value = lower[i + needle.len()..].trim_start();
                !(value.starts_with('#') || value.starts_with("data:image/"))
            })
        })
        || lower.contains("@import")
}

/// The SVG answered by an agent: the first `<svg … </svg>` in its output.
pub fn extract(output: &str) -> Option<String> {
    let start = output.find("<svg")?;
    let end = output.rfind("</svg>")? + "</svg>".len();
    (end > start).then(|| output[start..end].to_string())
}

/// The restyle prompt: only the SVG and the style brief go to the agent.
pub fn restyle_prompt(tier_name: &str, svg: &str) -> String {
    format!(
        "Redraw this SVG as a board piece for a {tier_name} in a 2.5D tabletop game.\n\
         Style brief: flat vector, isometric three-quarter view (seen from above at about \
         58°, turned 45°), a clear silhouette that reads at 44 px, two or three tones of one \
         accent colour plus a dark outline, a soft shadow under it, no text, no gradients \
         beyond two stops, transparent background.\n\
         Rules: answer with one complete <svg> element and nothing else; include a viewBox; \
         no <script>, no event attributes, no external images, fonts or links; under 64 KB.\n\n\
         The SVG:\n{svg}"
    )
}

/// Reads and checks an icon file.
pub fn read_checked(path: &Path) -> Result<String, String> {
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if meta.len() as usize > MAX_BYTES {
        return Err(format!(
            "It's {} KB; pieces must be under {} KB.",
            meta.len() / 1024,
            MAX_BYTES / 1024
        ));
    }
    let svg =
        std::fs::read_to_string(path).map_err(|_| "That file isn't a text SVG.".to_string())?;
    validate(&svg)?;
    Ok(svg)
}

#[cfg(test)]
mod tests {
    use super::*;

    const OK: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><rect fill="url(#g)" width="10" height="10"/></svg>"##;

    #[test]
    fn a_plain_svg_passes() {
        assert_eq!(validate(OK), Ok(()));
    }

    #[test]
    fn scripts_handlers_and_external_images_are_refused() {
        let script = OK.replace("<rect", "<script>alert(1)</script><rect");
        assert!(validate(&script).unwrap_err().contains("script"));
        let handler = OK.replace("<rect", "<rect onload=\"x()\"");
        assert!(validate(&handler).unwrap_err().contains("event"));
        let external = OK.replace("<rect", "<image href=\"https://x/y.png\"/><rect");
        assert!(validate(&external).unwrap_err().contains("outside"));
        let no_box = "<svg xmlns=\"http://www.w3.org/2000/svg\"><rect/></svg>";
        assert!(validate(no_box).unwrap_err().contains("viewBox"));
        let big = OK.replace("<rect", &format!("<!--{}--><rect", "x".repeat(MAX_BYTES)));
        assert!(validate(&big).unwrap_err().contains("KB"));
    }

    #[test]
    fn the_svg_is_found_in_chatty_output() {
        let out = format!("Here you go:\n```svg\n{OK}\n```\nDone.");
        assert_eq!(extract(&out).as_deref(), Some(OK));
        assert_eq!(extract("no drawing"), None);
    }
}
