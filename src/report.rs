use crate::analyze::{Finding, Status};
use std::fmt::Write as _;

pub fn preview(text: &str, max: usize) -> String {
    let one = crate::extract::normalize(text);
    if one.chars().count() <= max {
        one
    } else {
        let mut s: String = one.chars().take(max.saturating_sub(1)).collect();
        s.push('…');
        s
    }
}

pub fn location(f: &Finding) -> String {
    format!("{}:{}:{}", f.path.display(), f.comment.line, f.comment.col)
}

pub fn text(findings: &[Finding], verbose: bool) -> String {
    let mut out = String::new();
    for f in findings {
        match &f.status {
            Status::Violation => {
                _ = writeln!(
                    out,
                    "{}: {} not allowed: {}",
                    location(f),
                    f.comment.kind.label(),
                    preview(&f.comment.text, 100)
                );
            }
            Status::Pragma(p) if verbose => {
                _ = writeln!(
                    out,
                    "{}: ok [pragma ({p})]: {}",
                    location(f),
                    preview(&f.comment.text, 100)
                );
            }
            Status::AllowedKind(k) if verbose => {
                _ = writeln!(
                    out,
                    "{}: ok [{k}]: {}",
                    location(f),
                    preview(&f.comment.text, 100)
                );
            }
            _ => {}
        }
    }
    out
}

pub fn agent_message(violations: &[&Finding], token: &str, context: &str) -> String {
    let mut s = format!(
        "BLOCKED by ai-cant-comment: {context} adds {} new comment(s). The user forbids adding comments (including docstrings and doc comments) unless they explicitly allow it.\n\n",
        violations.len()
    );
    for f in violations.iter().take(25) {
        _ = writeln!(s, "  {}  {}", location(f), preview(&f.comment.text, 100));
    }
    if violations.len() > 25 {
        _ = writeln!(s, "  ... and {} more", violations.len() - 25);
    }
    _ = write!(
        s,
        "\nWhat to do: redo the change WITHOUT these comments. Express intent through clear names and structure instead. \
Do not try to work around this check (no editing the ai-cant-comment config or the Claude Code settings, no writing files through the shell to dodge it). \
If a comment is genuinely necessary, finish the code without it and tell the user which comment you would add and why; \
only the user can allow it, by writing [[{token}]] (or [[{token}: <path-glob>]]) in their next message.\n"
    );
    s
}
