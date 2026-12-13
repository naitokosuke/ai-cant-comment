use crate::analyze::{Finding, Status};
use crate::ledger::preview;
use std::fmt::Write as _;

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
            other if verbose => {
                let why = match other {
                    Status::Pragma(p) => format!("pragma ({p})"),
                    Status::AllowedKind(k) => k.clone(),
                    Status::Approved => "approved in ledger".into(),
                    Status::Violation => unreachable!(),
                };
                _ = writeln!(
                    out,
                    "{}: ok [{}]: {}",
                    location(f),
                    why,
                    preview(&f.comment.text, 100)
                );
            }
            _ => {}
        }
    }
    out
}

fn gh_escape(s: &str) -> String {
    s.replace('%', "%25")
        .replace('\r', "%0D")
        .replace('\n', "%0A")
        .replace(':', "%3A")
        .replace(',', "%2C")
}

fn gh_msg(s: &str) -> String {
    s.replace('%', "%25")
        .replace('\r', "%0D")
        .replace('\n', "%0A")
}

pub fn github(findings: &[Finding]) -> String {
    let mut out = String::new();
    for f in findings {
        let file = gh_escape(&f.path.to_string_lossy());
        match &f.status {
            Status::Violation => {
                _ = writeln!(
                    out,
                    "::error file={file},line={},endLine={},col={},title=ai-cant-comment::{}",
                    f.comment.line,
                    f.comment.end_line,
                    f.comment.col,
                    gh_msg(&format!(
                        "New {} is not allowed: {}",
                        f.comment.kind.label(),
                        preview(&f.comment.text, 120)
                    ))
                );
            }
            Status::Approved => {
                _ = writeln!(
                    out,
                    "::notice file={file},line={},title=ai-cant-comment approved comment::{}",
                    f.comment.line,
                    gh_msg(&format!(
                        "Approved via ledger (review it): {}",
                        preview(&f.comment.text, 120)
                    ))
                );
            }
            _ => {}
        }
    }
    out
}

pub fn agent_message(violations: &[&Finding], token: &str, context: &str) -> String {
    let mut s = format!(
        "BLOCKED by ai-cant-comment: {context} adds {} new comment(s). This repository forbids adding comments (including docstrings and doc comments) unless the user explicitly allows it.\n\n",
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
Do not try to work around this check (no editing .ai-cant-comment.toml, the ledger, git hooks or .claude settings, no writing files through the shell to dodge it). \
If a comment is genuinely necessary, finish the code without it and tell the user which comment you would add and why; \
only the user can allow it, by writing [[{token}]] (or [[{token}: <path-glob>]]) in their next message.\n"
    );
    s
}
