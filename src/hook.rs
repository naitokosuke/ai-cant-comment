use crate::analyze::{self, Finding};
use crate::config::Config;
use crate::git::Mode;
use crate::ledger::Ledger;
use crate::{guard, report, scan, state};
use anyhow::Result;
use serde_json::Value;
use std::io::Read;
use std::path::{Path, PathBuf};

pub enum Outcome {
    Allow(Option<String>),
    Block(String),
}

pub fn read_stdin_json() -> Result<Value> {
    let mut buf = String::new();
    std::io::stdin().read_to_string(&mut buf)?;
    if buf.trim().is_empty() {
        return Ok(Value::Null);
    }
    Ok(serde_json::from_str(&buf)?)
}

fn s<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k).and_then(Value::as_str)
}

fn cwd_of(input: &Value) -> PathBuf {
    s(input, "cwd")
        .map(PathBuf::from)
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."))
}

fn resolve(cwd: &Path, p: &str) -> PathBuf {
    let pb = PathBuf::from(p);
    if pb.is_absolute() {
        pb
    } else {
        cwd.join(pb)
    }
}

fn normalize_path(p: &Path) -> PathBuf {
    if let Ok(c) = std::fs::canonicalize(p) {
        return c;
    }
    if let (Some(parent), Some(name)) = (p.parent(), p.file_name()) {
        if let Ok(c) = std::fs::canonicalize(parent) {
            return c.join(name);
        }
        let np = normalize_path(parent);
        return np.join(name);
    }
    p.to_path_buf()
}

fn apply_edit(content: &str, old: &str, new: &str, all: bool) -> Option<String> {
    if old.is_empty() {
        return if content.is_empty() {
            Some(new.to_owned())
        } else {
            None
        };
    }
    if !content.contains(old) {
        return None;
    }
    Some(if all {
        content.replace(old, new)
    } else {
        content.replacen(old, new, 1)
    })
}

struct PlannedWrite {
    raw: PathBuf,
    path: PathBuf,
    old: Option<String>,
    new: String,
    snippet: bool,
}

fn plan_write(tool: &str, ti: &Value, cwd: &Path) -> Option<PlannedWrite> {
    let file = s(ti, "file_path")
        .or_else(|| s(ti, "path"))
        .or_else(|| s(ti, "notebook_path"))?;
    let raw = resolve(cwd, file);
    let path = normalize_path(&raw);
    let disk = std::fs::read(&path)
        .ok()
        .map(|b| String::from_utf8_lossy(&b).into_owned());
    if tool == "NotebookEdit" {
        if s(ti, "edit_mode") == Some("delete") || s(ti, "cell_type") == Some("markdown") {
            return None;
        }
        let new = s(ti, "new_source")?.to_owned();
        let old = disk.as_deref().map(notebook_code).unwrap_or_default();
        return Some(PlannedWrite {
            raw: raw.with_extension("py"),
            path: path.with_extension("py"),
            old: Some(old),
            new,
            snippet: true,
        });
    }
    let change = match tool {
        "Edit" => edit_change(ti, disk),
        "MultiEdit" => multi_edit_change(ti, disk)?,
        _ => Change {
            old: disk,
            new: s(ti, "content")?.to_owned(),
            snippet: false,
        },
    };
    Some(PlannedWrite {
        raw,
        path,
        old: change.old,
        new: change.new,
        snippet: change.snippet,
    })
}

struct Change {
    old: Option<String>,
    new: String,
    snippet: bool,
}

fn replace_all(v: &Value) -> bool {
    v.get("replace_all")
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

fn edit_change(ti: &Value, disk: Option<String>) -> Change {
    let old_s = s(ti, "old_string").unwrap_or("");
    let new_s = s(ti, "new_string").unwrap_or("");
    match disk
        .as_deref()
        .and_then(|d| apply_edit(d, old_s, new_s, replace_all(ti)))
    {
        Some(new) => Change {
            old: disk,
            new,
            snippet: false,
        },
        None => Change {
            old: Some(old_s.to_owned()),
            new: new_s.to_owned(),
            snippet: true,
        },
    }
}

fn multi_edit_change(ti: &Value, disk: Option<String>) -> Option<Change> {
    let edits = ti.get("edits")?.as_array()?;
    let mut cur = disk.clone().unwrap_or_default();
    for e in edits {
        let o = s(e, "old_string").unwrap_or("");
        let n = s(e, "new_string").unwrap_or("");
        let Some(next) = apply_edit(&cur, o, n, replace_all(e)) else {
            let olds: Vec<&str> = edits.iter().filter_map(|e| s(e, "old_string")).collect();
            let news: Vec<&str> = edits.iter().filter_map(|e| s(e, "new_string")).collect();
            return Some(Change {
                old: Some(olds.join("\n")),
                new: news.join("\n"),
                snippet: true,
            });
        };
        cur = next;
    }
    Some(Change {
        old: disk,
        new: cur,
        snippet: false,
    })
}

fn notebook_code(nb: &str) -> String {
    let Ok(v) = serde_json::from_str::<Value>(nb) else {
        return String::new();
    };
    let mut out = String::new();
    if let Some(cells) = v.get("cells").and_then(Value::as_array) {
        for c in cells {
            if s(c, "cell_type") != Some("code") {
                continue;
            }
            match c.get("source") {
                Some(Value::String(t)) => out.push_str(t),
                Some(Value::Array(a)) => a
                    .iter()
                    .filter_map(Value::as_str)
                    .for_each(|l| out.push_str(l)),
                _ => {}
            }
            out.push('\n');
        }
    }
    out
}

fn grant_for(input: &Value, cfg: &Config) -> Option<state::Grant> {
    let sid = s(input, "session_id")?;
    state::load_grant(sid, cfg.raw.grant_ttl_minutes)
}

pub fn pre_tool_use(input: &Value) -> Result<Outcome> {
    let tool = s(input, "tool_name").unwrap_or("");
    let ti = input.get("tool_input").cloned().unwrap_or(Value::Null);
    let cwd = cwd_of(input);

    if matches!(tool, "Bash" | "PowerShell" | "Monitor") {
        let cfg = Config::load(&scan::root_for(&cwd))?;
        if !cfg.raw.guard_shell {
            return Ok(Outcome::Allow(None));
        }
        let cmd = s(&ti, "command").unwrap_or("");
        return Ok(match guard::check(cmd, cfg.enabled)? {
            Some(reason) => Outcome::Block(guard::message(reason)),
            None => Outcome::Allow(None),
        });
    }

    let Some(plan) = plan_write(tool, &ti, &cwd) else {
        return Ok(Outcome::Allow(None));
    };
    let cwd_c = std::fs::canonicalize(&cwd).unwrap_or(cwd.clone());
    let root = plan
        .path
        .parent()
        .and_then(crate::config::find_root_opt)
        .or_else(|| crate::config::find_root_opt(&cwd_c))
        .unwrap_or(cwd_c);
    let cfg = Config::load(&root)?;
    let rel = cfg.rel(&plan.path);

    let shown = if rel.is_absolute() {
        plan.raw.clone()
    } else {
        rel.clone()
    };
    let reserved = |what: &str| {
        Outcome::Block(format!(
            "BLOCKED by ai-cant-comment: {} is {what}. It controls the no-comment rule, its approvals or the hooks that enforce it, so only the human user may change it. \
Do not edit it or work around this. If a change is needed, ask the user to make it.",
            shown.display()
        ))
    };
    if (!rel.is_absolute() && cfg.is_protected(&rel))
        || cfg.is_protected(&plan.raw)
        || cfg.is_protected(&plan.path)
    {
        return Ok(reserved("reserved for the human user"));
    }
    if let Some(t) = crate::protect::global_target(&plan.raw, &plan.path) {
        return Ok(reserved(&format!(
            "inside {} (global ai-cant-comment / Claude Code / git hook settings)",
            t.display()
        )));
    }
    if tool != "NotebookEdit"
        && crate::protect::is_gitconfig(&plan.raw, &plan.path)
        && crate::protect::gitconfig_change_is_sensitive(plan.old.as_deref(), &plan.new)
    {
        return Ok(reserved(
            "a git config file, and this edit changes core.hooksPath or [include] lines",
        ));
    }
    if rel.is_absolute() {
        return Ok(Outcome::Allow(None));
    }

    let mut ledger = Ledger::load(&cfg.ledger_path())?;
    let findings = if plan.snippet {
        snippet_findings(&cfg, &rel, plan.old.as_deref(), &plan.new, &ledger)
    } else {
        analyze::analyze(&cfg, &rel, plan.old.as_deref(), &plan.new, &ledger)
    };
    let violations: Vec<&Finding> = findings.iter().filter(|f| f.is_violation()).collect();
    if violations.is_empty() {
        return Ok(Outcome::Allow(None));
    }
    if let Some(g) = grant_for(input, &cfg) {
        if g.covers(&rel) {
            for f in &violations {
                ledger.add(&f.path, &f.fingerprint, &f.comment.text);
            }
            ledger.save()?;
            return Ok(Outcome::Allow(Some(format!(
                "ai-cant-comment: {} comment(s) in {} allowed by the user's grant and recorded in {}",
                violations.len(),
                rel.display(),
                cfg.raw.ledger
            ))));
        }
    }
    let ctx = format!("this {tool} on {}", rel.display());
    Ok(Outcome::Block(report::agent_message(
        &violations,
        &cfg.raw.grant_token,
        &ctx,
    )))
}

fn snippet_findings(
    cfg: &Config,
    rel: &Path,
    old: Option<&str>,
    new: &str,
    ledger: &Ledger,
) -> Vec<Finding> {
    analyze::analyze(cfg, rel, old, new, ledger)
}

pub fn user_prompt_submit(input: &Value) -> Result<Outcome> {
    let cwd = cwd_of(input);
    let root = scan::root_for(&cwd);
    let cfg = Config::load(&root)?;
    let Some(sid) = s(input, "session_id") else {
        return Ok(Outcome::Allow(None));
    };
    let prompt = s(input, "prompt").unwrap_or("");

    if let Some(fps) = current_violation_fps(&cfg) {
        drop(state::save_baseline(sid, &fps));
    }

    if let Some(globs) = state::parse_grant(prompt, &cfg.raw.grant_token) {
        if let Some(why) = crate::ancestry::launched_by_agent() {
            state::clear_grant(sid);
            return Ok(Outcome::Block(format!(
                "ai-cant-comment: [[{}]] was not accepted, because this Claude Code session did not come from you: {why}. \
An agent that starts another agent cannot grant itself permission to add comments. \
Type the grant in a Claude Code session that you started yourself.",
                cfg.raw.grant_token
            )));
        }
        let scope = if globs.is_empty() {
            "all files".to_owned()
        } else {
            globs.join(", ")
        };
        state::save_grant(&state::Grant {
            session_id: sid.to_owned(),
            created_at: state::now(),
            globs,
        })?;
        Ok(Outcome::Allow(Some(format!(
                    "[ai-cant-comment] The user explicitly allowed adding code comments for this turn only (scope: {scope}). \
    Comments you add now are recorded as human-approved. Add only comments the user asked for or that are clearly necessary."
                ))))
    } else {
        state::clear_grant(sid);
        Ok(Outcome::Allow(None))
    }
}

fn current_violation_fps(cfg: &Config) -> Option<Vec<String>> {
    crate::git::toplevel(&cfg.root)?;
    let ledger = Ledger::load(&cfg.ledger_path()).ok()?;
    let res = scan::scan_git(cfg, Mode::Worktree, &ledger).ok()?;
    Some(
        res.violations()
            .iter()
            .map(|f| f.fingerprint.clone())
            .collect(),
    )
}

pub fn stop(input: &Value) -> Result<Outcome> {
    if input
        .get("stop_hook_active")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return Ok(Outcome::Allow(None));
    }
    let cwd = cwd_of(input);
    let root = scan::root_for(&cwd);
    let cfg = Config::load(&root)?;
    if crate::git::toplevel(&cfg.root).is_none() {
        return Ok(Outcome::Allow(None));
    }
    let Some(sid) = s(input, "session_id") else {
        return Ok(Outcome::Allow(None));
    };
    let mut ledger = Ledger::load(&cfg.ledger_path())?;
    let res = scan::scan_git(&cfg, Mode::Worktree, &ledger)?;
    let Some(baseline) = state::load_baseline(sid) else {
        let fps: Vec<String> = res
            .violations()
            .iter()
            .map(|f| f.fingerprint.clone())
            .collect();
        drop(state::save_baseline(sid, &fps));
        return Ok(Outcome::Allow(None));
    };
    let fresh: Vec<&Finding> = res
        .violations()
        .into_iter()
        .filter(|f| !baseline.contains(&f.fingerprint))
        .collect();
    if fresh.is_empty() {
        return Ok(Outcome::Allow(None));
    }
    let grant = grant_for(input, &cfg);
    let (granted, blocked): (Vec<&Finding>, Vec<&Finding>) = fresh
        .into_iter()
        .partition(|f| grant.as_ref().is_some_and(|g| g.covers(&f.path)));
    if !granted.is_empty() {
        for f in &granted {
            ledger.add(&f.path, &f.fingerprint, &f.comment.text);
        }
        ledger.save()?;
    }
    if blocked.is_empty() {
        return Ok(Outcome::Allow(None));
    }
    Ok(Outcome::Block(report::agent_message(
        &blocked,
        &cfg.raw.grant_token,
        "your work in this turn (files changed outside the Edit/Write tools)",
    )))
}

pub fn settings_candidates(root: &Path) -> Vec<PathBuf> {
    let mut v = vec![
        root.join(".claude/settings.json"),
        root.join(".claude/settings.local.json"),
    ];
    v.extend(crate::protect::claude_user_settings());
    for dir in crate::setup::managed_dirs() {
        v.push(dir.join("managed-settings.json"));
        if let Ok(rd) = std::fs::read_dir(dir.join("managed-settings.d")) {
            v.extend(rd.flatten().map(|e| e.path()));
        }
    }
    v
}

pub fn config_change(input: &Value) -> Outcome {
    if s(input, "source") == Some("policy_settings") || s(input, "source") == Some("skills") {
        return Outcome::Allow(None);
    }
    let cwd = cwd_of(input);
    let root = scan::root_for(&cwd);
    if let Some(fp) = s(input, "file_path") {
        if let Ok(text) = std::fs::read_to_string(fp) {
            if let Ok(v) = serde_json::from_str::<Value>(&text) {
                if v.get("disableAllHooks").and_then(Value::as_bool) == Some(true) {
                    return Outcome::Block(
                        "ai-cant-comment: refusing to reload settings that disable all hooks"
                            .into(),
                    );
                }
            }
        }
    }
    let still_wired = settings_candidates(&root)
        .iter()
        .any(|p| std::fs::read_to_string(p).is_ok_and(|t| t.contains("hook claude pre-tool-use")));
    if !still_wired {
        return Outcome::Block(
            "ai-cant-comment: refusing to reload settings that remove the ai-cant-comment hooks"
                .into(),
        );
    }
    Outcome::Allow(None)
}

pub fn session_start(input: &Value) -> Result<Outcome> {
    let cwd = cwd_of(input);
    let cfg = Config::load(&scan::root_for(&cwd))?;
    if !cfg.enabled {
        return Ok(Outcome::Allow(None));
    }
    Ok(Outcome::Allow(Some(format!(
        "[ai-cant-comment] This repository forbids adding code comments, docstrings and doc comments. Write self-explanatory code instead; edits that add comments are rejected automatically. Tool directives such as `# noqa` or `// eslint-disable-next-line` are fine. Only the user can allow comments, by writing [[{}]] in a message.",
        cfg.raw.grant_token
    ))))
}
