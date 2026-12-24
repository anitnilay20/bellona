//! Discovery and setup requests and their briefs.

use super::*;

/// The tasks a discovery report lists after its `Tasks:` line, at most 20.
pub fn discovered_tasks(report: &str) -> Vec<String> {
    let lines: Vec<&str> = report.lines().collect();
    let Some(start) = lines.iter().rposition(|l| {
        let l = l.trim().trim_matches(['*', '#', '_']).trim();
        l.eq_ignore_ascii_case("tasks:") || l.eq_ignore_ascii_case("tasks")
    }) else {
        return Vec::new();
    };
    lines[start + 1..]
        .iter()
        .filter_map(|l| bullet(l))
        .filter(|t| !t.trim_end_matches('.').eq_ignore_ascii_case("none"))
        .take(20)
        .collect()
}

/// What the orchestrator says when discovery finishes: what it found, and who each
/// task would go to.
pub fn discovery_line(slug: &str, tasks: &[ProposedTask]) -> String {
    if tasks.is_empty() {
        return format!(
            "Discovery ({slug}) finished and found nothing new to hand out. Open its chat to \
             read what it checked."
        );
    }
    let mut out = format!(
        "Discovery ({slug}) finished. It found {} to do; here's who I'd give each to:",
        if tasks.len() == 1 {
            "one thing".to_string()
        } else {
            format!("{} things", tasks.len())
        }
    );
    for t in tasks {
        let who = t
            .coordinator
            .as_deref()
            .unwrap_or("you pick, or a new coordinator");
        out.push_str(&format!("\n• {} → {who}", t.text));
    }
    out
}
