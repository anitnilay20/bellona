use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FilterRule {
    pub drop_prefixes: Vec<String>,
    pub drop_contains: Vec<String>,
    pub max_lines: usize,
}

impl Default for FilterRule {
    fn default() -> Self {
        Self {
            drop_prefixes: vec![
                "Compiling ".into(),
                "Downloading ".into(),
                "Downloaded ".into(),
                "Checking ".into(),
                "Updating ".into(),
                "Fresh ".into(),
            ],
            drop_contains: vec![
                "Blocking waiting for file lock".into(),
                "... ok".into(),
            ],
            max_lines: 120,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompressedOutput {
    pub compressed: String,
    pub raw_bytes: usize,
    pub compressed_bytes: usize,
    pub estimated_tokens_saved: u64,
}

/// Built-in `tokf`-style output compressor.
/// Strips ANSI codes, build chatter, and passing-test noise for the LLM context,
/// while leaving the raw stream untouched for the IDE's `Live PTY` tab.
pub fn compress_command_output(raw: &str, rule: &FilterRule) -> CompressedOutput {
    let raw_bytes = raw.len();
    let mut kept: Vec<String> = Vec::new();
    let mut dropped_count = 0usize;

    for raw_line in raw.lines() {
        let clean = strip_ansi(raw_line);
        let trimmed = clean.trim();
        if trimmed.is_empty() {
            continue;
        }
        let drop_pref = rule.drop_prefixes.iter().any(|p| trimmed.starts_with(p));
        let drop_cont = rule.drop_contains.iter().any(|c| trimmed.contains(c));
        if drop_pref || drop_cont {
            dropped_count += 1;
            continue;
        }
        kept.push(clean);
    }

    if kept.len() > rule.max_lines {
        let head = rule.max_lines / 3;
        let tail = rule.max_lines - head;
        let omitted = kept.len() - rule.max_lines;
        let mut truncated = Vec::with_capacity(rule.max_lines + 1);
        truncated.extend_from_slice(&kept[..head]);
        truncated.push(format!("... [{omitted} lines omitted by bellona-compressor] ..."));
        truncated.extend_from_slice(&kept[kept.len() - tail..]);
        kept = truncated;
    }

    if dropped_count > 0 {
        kept.push(format!(
            "[bellona-filter: stripped {dropped_count} verbose lines]"
        ));
    }

    let compressed = kept.join("\n");
    let compressed_bytes = compressed.len();
    let saved_bytes = raw_bytes.saturating_sub(compressed_bytes);
    let estimated_tokens_saved = (saved_bytes as u64) / 4;

    CompressedOutput {
        compressed,
        raw_bytes,
        compressed_bytes,
        estimated_tokens_saved,
    }
}

fn strip_ansi(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.peek() == Some(&'[') {
            chars.next();
            for nc in chars.by_ref() {
                if nc.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compresses_cargo_test_noise_and_keeps_errors() {
        let raw = "\
   Compiling serde v1.0.230
   Compiling tokio v1.54.1
   Compiling bellona-core v0.1.0
running 3 tests
test a::ok_1 ... ok
test a::ok_2 ... ok
test a::fail_3 ... FAILED
error[E0308]: mismatched types
test result: FAILED. 2 passed; 1 failed;
";
        let res = compress_command_output(raw, &FilterRule::default());
        assert!(!res.compressed.contains("Compiling serde"));
        assert!(!res.compressed.contains("test a::ok_1 ... ok"));
        assert!(res.compressed.contains("test a::fail_3 ... FAILED"));
        assert!(res.compressed.contains("error[E0308]: mismatched types"));
        assert!(res.estimated_tokens_saved > 0);
    }
}
