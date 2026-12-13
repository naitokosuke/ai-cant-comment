use crate::analyze::{Finding, Status};
use crate::ledger::preview;

pub fn location(f: &Finding) -> String {
    format!("{}:{}:{}", f.path.display(), f.comment.line, f.comment.col)
}

pub fn text(findings: &[Finding], verbose: bool) -> String {
    let mut out = String::new();
    for f in findings {
        match &f.status {
            Status::Violation => out.push_str(&format!("{}: {} not allowed: {}\n", location(f), f.comment.kind.label(), preview(&f.comment.text, 100))),
            other if verbose => {
                let why = match other {
                    Status::Pragma(p) => format!("pragma ({p})"),
                    Status::AllowedKind(k) => k.clone(),
                    Status::Approved => "approved in ledger".into(),
                    Status::Violation => unreachable!(),
                };
                out.push_str(&format!("{}: ok [{}]: {}\n", location(f), why, preview(&f.comment.text, 100)));
            }
            _ => {}
        }
    }
    out
}

fn gh_escape(s: &str) -> String {
    s.replace('%', "%25").replace('\r', "%0D").replace('\n', "%0A").replace(':', "%3A").replace(',', "%2C")
}

fn gh_msg(s: &str) -> String {
    s.replace('%', "%25").replace('\r', "%0D").replace('\n', "%0A")
}

pub fn github(findings: &[Finding]) -> String {
    let mut out = String::new();
    for f in findings {
        let file = gh_escape(&f.path.to_string_lossy());
        match &f.status {
            Status::Violation => out.push_str(&format!(
                "::error file={file},line={},endLine={},col={},title=ai-cant-comment::{}\n",
                f.comment.line,
                f.comment.end_line,
                f.comment.col,
                gh_msg(&format!("New {} is not allowed: {}", f.comment.kind.label(), preview(&f.comment.text, 120)))
            )),
            Status::Approved => out.push_str(&format!(
                "::notice file={file},line={},title=ai-cant-comment approved comment::{}\n",
                f.comment.line,
                gh_msg(&format!("Approved via ledger (review it): {}", preview(&f.comment.text, 120)))
            )),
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
        s.push_str(&format!("  {}  {}\n", location(f), preview(&f.comment.text, 100)));
    }
    if violations.len() > 25 {
        s.push_str(&format!("  ... and {} more\n", violations.len() - 25));
    }
    s.push_str(&format!(
        "\nWhat to do: redo the change WITHOUT these comments. Express intent through clear names and structure instead. \
Do not try to work around this check (no editing .ai-cant-comment.toml, the ledger, git hooks or .claude settings, no writing files through the shell to dodge it). \
If a comment is genuinely necessary, finish the code without it and tell the user which comment you would add and why; \
only the user can allow it, by writing [[{token}]] (or [[{token}: <path-glob>]]) in their next message.\n"
    ));
    s
}
