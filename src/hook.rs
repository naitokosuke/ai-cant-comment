use crate::analyze::{self, Finding};
use crate::config::{self, Config};
use crate::snapshot::{self, Snapshot};
use crate::{guard, report, state};
use anyhow::Result;
use serde_json::Value;
use std::io::Read;
use std::path::{Path, PathBuf};

pub enum Outcome {
    Allow(Option<String>),
    Notice(String),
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

pub fn project_root(input: &Value) -> PathBuf {
    let dir = std::env::var_os("CLAUDE_PROJECT_DIR")
        .map(PathBuf::from)
        .filter(|d| d.is_absolute())
        .unwrap_or_else(|| cwd_of(input));
    std::fs::canonicalize(&dir).unwrap_or(dir)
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
    target: PathBuf,
    old: Option<String>,
    new: String,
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
            target: path,
            old: Some(old),
            new,
        });
    }
    let change = match tool {
        "Edit" => edit_change(ti, disk),
        "MultiEdit" => multi_edit_change(ti, disk)?,
        _ => Change {
            old: disk,
            new: s(ti, "content")?.to_owned(),
        },
    };
    Some(PlannedWrite {
        raw,
        target: path.clone(),
        path,
        old: change.old,
        new: change.new,
    })
}

struct Change {
    old: Option<String>,
    new: String,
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
        Some(new) => Change { old: disk, new },
        None => Change {
            old: Some(old_s.to_owned()),
            new: new_s.to_owned(),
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
            });
        };
        cur = next;
    }
    Some(Change {
        old: disk,
        new: cur,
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
    let cfg = Config::load()?;

    if matches!(tool, "Bash" | "PowerShell" | "Monitor") {
        if !cfg.raw.guard_shell {
            return Ok(Outcome::Allow(None));
        }
        let cmd = s(&ti, "command").unwrap_or("");
        let check = if tool == "PowerShell" {
            guard::check_text
        } else {
            guard::check
        };
        return Ok(match check(cmd)? {
            Some(reason) => Outcome::Block(guard::message(reason)),
            None => Outcome::Allow(None),
        });
    }

    let Some(plan) = plan_write(tool, &ti, &cwd) else {
        return Ok(Outcome::Allow(None));
    };
    let root = project_root(input);
    let key = config::key(&root, &plan.path);
    let off = cfg.off_for(&plan.path);

    let shown = if key.is_absolute() {
        plan.raw.clone()
    } else {
        key.clone()
    };
    let reserved = |what: &str| {
        Outcome::Block(format!(
            "BLOCKED by ai-cant-comment: {} is {what}. It controls the no-comment rule, its grants or the hooks that enforce it, so only the human user may change it. \
Do not edit it or work around this. If a change is needed, ask the user to make it.",
            shown.display()
        ))
    };
    let on = off.is_none();
    if cfg.is_protected(&key, on)
        || cfg.is_protected(&plan.raw, on)
        || cfg.is_protected(&plan.path, on)
    {
        return Ok(reserved("reserved for the human user"));
    }
    if let Some(t) = crate::protect::global_target(&plan.raw, &plan.path) {
        return Ok(reserved(&format!(
            "inside {} (global ai-cant-comment or Claude Code settings)",
            t.display()
        )));
    }
    if !on || crate::ignored::is_ignored(&cfg, &root, &plan.target) {
        return Ok(Outcome::Allow(None));
    }

    let findings = analyze::analyze(&cfg, &key, plan.old.as_deref(), &plan.new);
    let violations: Vec<&Finding> = findings.iter().filter(|f| f.is_violation()).collect();
    if violations.is_empty() {
        return Ok(Outcome::Allow(None));
    }
    if grant_for(input, &cfg).is_some_and(|g| g.covers(&key)) {
        return Ok(Outcome::Allow(Some(format!(
            "ai-cant-comment: {} comment(s) in {} allowed by the user's grant",
            violations.len(),
            key.display()
        ))));
    }
    let ctx = format!("this {tool} on {}", key.display());
    Ok(Outcome::Block(report::agent_message(
        &violations,
        &cfg.raw.grant_token,
        &ctx,
    )))
}

pub fn user_prompt_submit(input: &Value) -> Result<Outcome> {
    let cfg = Config::load()?;
    let Some(sid) = s(input, "session_id") else {
        return Ok(Outcome::Allow(None));
    };
    let outcome = grant_from_prompt(&cfg, sid, s(input, "prompt").unwrap_or(""))?;
    let root = project_root(input);
    if cfg.off_for(&root).is_none() {
        let snap = Snapshot::take(&cfg, &root, snapshot::load(sid).as_ref());
        snapshot::save(sid, &snap)?;
    }
    Ok(outcome)
}

fn grant_from_prompt(cfg: &Config, sid: &str, prompt: &str) -> Result<Outcome> {
    let Some(globs) = state::parse_grant(prompt, &cfg.raw.grant_token) else {
        state::clear_grant(sid);
        return Ok(Outcome::Allow(None));
    };
    if let Some(why) = crate::ancestry::launched_by_agent() {
        state::clear_grant(sid);
        return Ok(Outcome::Block(format!(
            "ai-cant-comment: [[{}]] was not accepted, because {why}. \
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
Add only comments the user asked for or that are clearly necessary."
    ))))
}

pub fn stop(input: &Value) -> Result<Outcome> {
    if input
        .get("stop_hook_active")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return Ok(Outcome::Allow(None));
    }
    let cfg = Config::load()?;
    let root = project_root(input);
    let Some(sid) = s(input, "session_id") else {
        return Ok(Outcome::Allow(None));
    };
    if cfg.off_for(&root).is_some() {
        return Ok(Outcome::Allow(None));
    }
    let Some(before) = snapshot::load(sid).filter(|b| b.root == root) else {
        let snap = Snapshot::take(&cfg, &root, None);
        snapshot::save(sid, &snap)?;
        return Ok(Outcome::Allow(None));
    };
    let fresh = before.fresh(&cfg);
    let grant = grant_for(input, &cfg);
    let blocked: Vec<&Finding> = fresh
        .findings
        .iter()
        .filter(|f| !grant.as_ref().is_some_and(|g| g.covers(&f.path)))
        .collect();
    if !blocked.is_empty() {
        return Ok(Outcome::Block(report::agent_message(
            &blocked,
            &cfg.raw.grant_token,
            "your work in this turn (files changed outside the Edit/Write tools)",
        )));
    }
    if !fresh.complete {
        return Ok(Outcome::Notice(format!(
            "ai-cant-comment: only the first {} files under {} were checked for comments written through the shell (max_scan_files in the global config)",
            cfg.raw.max_scan_files,
            root.display()
        )));
    }
    Ok(Outcome::Allow(None))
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
    let root = project_root(input);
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
    let cfg = Config::load()?;
    if cfg.off_for(&project_root(input)).is_some() {
        return Ok(Outcome::Allow(None));
    }
    Ok(Outcome::Allow(Some(format!(
        "[ai-cant-comment] The user forbids adding code comments, docstrings and doc comments. Write self-explanatory code instead; edits that add comments are rejected automatically. Tool directives such as `# noqa` or `// eslint-disable-next-line` are fine. Only the user can allow comments, by writing [[{}]] in a message.",
        cfg.raw.grant_token
    ))))
}
