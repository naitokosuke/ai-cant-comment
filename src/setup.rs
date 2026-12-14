use crate::config::{self, Config, CONFIG_FILE};
use anyhow::{Context, Result};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

pub struct InitArgs {
    pub config: bool,
    pub claude: bool,
    pub git_hook: bool,
    pub github: bool,
    pub user: bool,
    pub managed: bool,
    pub command: String,
}

pub fn managed_dirs() -> Vec<PathBuf> {
    if cfg!(target_os = "macos") {
        vec![PathBuf::from("/Library/Application Support/ClaudeCode")]
    } else if cfg!(windows) {
        vec![PathBuf::from(r"C:\Program Files\ClaudeCode")]
    } else {
        vec![PathBuf::from("/etc/claude-code")]
    }
}

const MATCHER: &str = "Write|Edit|MultiEdit|NotebookEdit|Bash|PowerShell|Monitor|mcp__.*";

pub fn init(root: &Path, mut a: InitArgs) -> Result<u8> {
    if a.managed {
        return init_managed(&a.command);
    }
    let mut implied = false;
    if !(a.config || a.claude || a.git_hook || a.github) {
        implied = true;
        a.config = true;
        a.claude = true;
        a.git_hook = crate::git::toplevel(root).is_some();
    }
    if implied && !a.user {
        if let Some(p) = user_level_claude_hooks() {
            println!(
                "skip   .claude/settings.json (hooks already active for every project via {})",
                p.display()
            );
            a.claude = false;
        }
    }
    if implied && a.git_hook {
        if let Some(dir) = global_hooks_running_ai_cant_comment(root) {
            println!(
                "skip   git pre-commit (global hooks in {} already run ai-cant-comment)",
                dir.display()
            );
            a.git_hook = false;
        }
    }
    if a.config {
        let p = root.join(CONFIG_FILE);
        if p.exists() {
            println!("skip   {} (already exists)", p.display());
        } else {
            std::fs::write(&p, CONFIG_TEMPLATE)?;
            println!("wrote  {}", p.display());
        }
    }
    if a.claude {
        let p = if a.user {
            PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".claude/settings.json")
        } else {
            root.join(".claude/settings.json")
        };
        let changed = merge_claude_settings(&p, &a.command)?;
        println!(
            "{}  {}",
            if changed { "wrote " } else { "skip  " },
            p.display()
        );
    }
    if a.git_hook {
        init_git_hook(root, &a.command)?;
    }
    if a.github {
        init_github(root)?;
    }
    Ok(0)
}

fn init_managed(command: &str) -> Result<u8> {
    let exe = std::env::current_exe()?.canonicalize()?;
    let cmd = if command == "ai-cant-comment" {
        exe.display().to_string()
    } else {
        command.to_owned()
    };
    let dir = managed_dirs()[0].join("managed-settings.d");
    let p = dir.join("ai-cant-comment.json");
    std::fs::create_dir_all(&dir)
        .with_context(|| format!("cannot create {} (run with sudo)", dir.display()))?;
    if p.exists() {
        std::fs::remove_file(&p)
            .with_context(|| format!("cannot replace {} (run with sudo)", p.display()))?;
    }
    merge_claude_settings(&p, &cmd)
        .with_context(|| format!("cannot write {} (run with sudo)", p.display()))?;
    println!("wrote  {}", p.display());
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let uid = std::fs::metadata(&exe).map_or(0, |m| m.uid());
        if uid != 0 {
            println!("warn   {} is not owned by root; an agent running as you could replace it. Copy it to /usr/local/bin with sudo and rerun with --command /usr/local/bin/ai-cant-comment.", exe.display());
        }
    }
    Ok(0)
}

fn init_git_hook(root: &Path, command: &str) -> Result<()> {
    let hooks = crate::git::git(root, &["rev-parse", "--git-path", "hooks"])
        .context("not a git repository")?;
    let dir = root.join(String::from_utf8_lossy(&hooks).trim());
    std::fs::create_dir_all(&dir)?;
    let p = dir.join("pre-commit");
    let line = format!("{command} check --staged --interactive || exit 1");
    if p.exists() {
        let cur = std::fs::read_to_string(&p).unwrap_or_default();
        if cur.contains("ai-cant-comment") || cur.contains(command) {
            println!("skip   {} (already calls ai-cant-comment)", p.display());
        } else {
            println!(
                "note   {} exists; add this line to it yourself:\n       {line}",
                p.display()
            );
        }
    } else {
        std::fs::write(&p, format!("#!/bin/sh\n{line}\n"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755))?;
        }
        println!("wrote  {}", p.display());
    }
    Ok(())
}

fn init_github(root: &Path) -> Result<()> {
    let p = root.join(".github/workflows/ai-cant-comment.yml");
    if p.exists() {
        println!("skip   {} (already exists)", p.display());
    } else {
        crate::state::ensure_parent(&p)?;
        std::fs::write(&p, GITHUB_WORKFLOW)?;
        println!(
            "wrote  {}  (edit the install step to point at where you host ai-cant-comment)",
            p.display()
        );
    }
    Ok(())
}

fn hook_entry(cmd: &str, event: &str) -> Value {
    json!({ "type": "command", "command": format!("{cmd} hook claude {event}"), "timeout": 30 })
}

pub fn merge_claude_settings(path: &Path, cmd: &str) -> Result<bool> {
    let mut v: Value = if path.exists() {
        serde_json::from_str(&std::fs::read_to_string(path)?)
            .with_context(|| format!("{} is not valid JSON", path.display()))?
    } else {
        json!({})
    };
    let hooks = v
        .as_object_mut()
        .context("settings must be a JSON object")?
        .entry("hooks")
        .or_insert_with(|| json!({}));
    let hooks = hooks
        .as_object_mut()
        .context("\"hooks\" must be an object")?;
    let mut changed = false;
    for (event, sub, matcher) in [
        ("PreToolUse", "pre-tool-use", Some(MATCHER)),
        ("UserPromptSubmit", "user-prompt-submit", None),
        ("Stop", "stop", None),
        ("ConfigChange", "config-change", None),
        ("SessionStart", "session-start", None),
    ] {
        let arr = hooks.entry(event).or_insert_with(|| json!([]));
        let arr = arr.as_array_mut().context("hook event must be an array")?;
        let already = arr.iter().any(|g| {
            g.get("hooks").and_then(Value::as_array).is_some_and(|hs| {
                hs.iter().any(|h| {
                    h.get("command")
                        .and_then(Value::as_str)
                        .is_some_and(|c| c.contains("hook claude"))
                })
            })
        });
        if already {
            continue;
        }
        let mut group = json!({ "hooks": [hook_entry(cmd, sub)] });
        if let Some(m) = matcher {
            group["matcher"] = json!(m);
        }
        arr.push(group);
        changed = true;
    }
    if changed {
        crate::state::ensure_parent(path)?;
        std::fs::write(path, serde_json::to_string_pretty(&v)? + "\n")?;
    }
    Ok(changed)
}

pub fn doctor(root: &Path) -> u8 {
    let mut bad = 0;
    let mut line = |ok: bool, what: String| {
        println!("{} {what}", if ok { "ok  " } else { "FAIL" });
        if !ok {
            bad += 1;
        }
    };
    println!("root: {}", root.display());
    println!("info global config: {}", global_config_desc());
    match Config::load(root) {
        Ok(c) => {
            line(
                true,
                format!(
                    "repo config: {}",
                    c.source.as_ref().map_or_else(
                        || "none (global config and defaults)".into(),
                        |p| p.display().to_string()
                    )
                ),
            );
            match &c.disabled_by {
                Some(why) => println!("info ai-cant-comment is OFF here: {why}"),
                None => println!("info ai-cant-comment is ON here"),
            }
        }
        Err(e) => line(false, format!("config: {e:#}")),
    }
    let on_path = std::env::var("PATH")
        .unwrap_or_default()
        .split(':')
        .any(|d| Path::new(d).join("ai-cant-comment").is_file());
    line(
        on_path,
        "`ai-cant-comment` is on PATH (hooks call it by name)".into(),
    );
    let claude_files = crate::hook::settings_candidates(root);
    let managed = claude_files
        .iter()
        .filter(|p| managed_dirs().iter().any(|d| p.starts_with(d)))
        .any(|p| std::fs::read_to_string(p).is_ok_and(|t| t.contains("hook claude")));
    println!(
        "info managed (agent-proof) hooks: {}",
        if managed {
            "yes"
        } else {
            "no (optional: sudo ai-cant-comment init --managed)"
        }
    );
    for ev in ["PreToolUse", "UserPromptSubmit", "Stop", "ConfigChange"] {
        let found = claude_files.iter().any(|p| {
            std::fs::read_to_string(p)
                .ok()
                .and_then(|t| serde_json::from_str::<Value>(&t).ok())
                .and_then(|v| v.get("hooks")?.get(ev).cloned())
                .is_some_and(|e| e.to_string().contains("hook claude"))
        });
        line(found, format!("Claude Code {ev} hook configured"));
    }
    if crate::git::toplevel(root).is_some() {
        line(
            git_hook_runs(root),
            "git pre-commit runs ai-cant-comment".into(),
        );
    }
    println!(
        "info CI workflow runs `ai-cant-comment check --base`: {}",
        if ci_runs(root) {
            "yes"
        } else {
            "no (optional)"
        }
    );
    let sd = crate::state::state_dir();
    let writable = std::fs::create_dir_all(&sd).is_ok();
    line(writable, format!("grant store writable: {}", sd.display()));
    println!(
        "info grant store vs agent shells: {}",
        grant_store_protection(&claude_files, &sd)
    );
    let _ = config::DEFAULT_LEDGER;
    u8::from(bad != 0)
}

fn settings_values(files: &[PathBuf]) -> Vec<Value> {
    files
        .iter()
        .filter_map(|p| std::fs::read_to_string(p).ok())
        .filter_map(|t| serde_json::from_str::<Value>(&t).ok())
        .collect()
}

fn covers(entry: &str, dir: &Path) -> bool {
    let e = entry.trim_end_matches("/**").trim_end_matches('/');
    let e = e
        .strip_prefix("//")
        .map_or_else(|| e.to_owned(), |rest| format!("/{rest}"));
    let p = config::expand_tilde(&e);
    p.is_absolute() && dir.starts_with(&p)
}

pub fn grant_store_protection(files: &[PathBuf], state: &Path) -> String {
    let vals = settings_values(files);
    let sandbox = |v: &Value, k: &str| v.get("sandbox").and_then(|s| s.get(k)).cloned();
    let enabled = vals
        .iter()
        .any(|v| sandbox(v, "enabled") == Some(Value::Bool(true)));
    let strict = vals
        .iter()
        .any(|v| sandbox(v, "allowUnsandboxedCommands") == Some(Value::Bool(false)));
    let denied = vals.iter().any(|v| {
        v.pointer("/sandbox/filesystem/denyWrite")
            .and_then(Value::as_array)
            .is_some_and(|a| a.iter().filter_map(Value::as_str).any(|e| covers(e, state)))
    });
    if enabled && strict && denied {
        "protected (Claude Code's Bash sandbox denies writes there, also for agents started from the shell)".into()
    } else {
        format!(
            "not protected by the OS: turn on Claude Code's Bash sandbox with \
sandbox.filesystem.denyWrite [\"{}\"] and sandbox.allowUnsandboxedCommands false (see README, \"Grants and sandboxes\")",
            state.display()
        )
    }
}

fn global_config_desc() -> String {
    let gpath = config::global_config_path();
    match &gpath {
        Some(p) if p.is_file() => format!(
            "{}{}",
            p.display(),
            std::fs::canonicalize(p)
                .ok()
                .filter(|c| c != p)
                .map(|c| format!(" -> {}", c.display()))
                .unwrap_or_default()
        ),
        Some(p) => format!("none ({} does not exist)", p.display()),
        None => "none (HOME is not set)".into(),
    }
}

fn git_hook_runs(root: &Path) -> bool {
    match (local_hooks_path(root), crate::protect::global_hooks_path()) {
        (Some(l), Some(g)) => println!("warn this repository sets core.hooksPath = {l}, which replaces your global hooks in {}; ai-cant-comment must be called from there", g.display()),
        (Some(l), None) => println!("info git hooks dir: {l} (core.hooksPath of this repository)"),
        (None, Some(g)) => println!("info git hooks dir: {} (global core.hooksPath)", g.display()),
        (None, None) => {}
    }
    let hooks = crate::git::git(root, &["rev-parse", "--git-path", "hooks"])
        .ok()
        .map(|b| root.join(String::from_utf8_lossy(&b).trim()));
    let pc = hooks.map(|d| d.join("pre-commit"));
    let direct = pc
        .as_ref()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .is_some_and(|t| t.contains("ai-cant-comment"));
    let framework = std::fs::read_to_string(root.join(".pre-commit-config.yaml"))
        .is_ok_and(|t| t.contains("ai-cant-comment"))
        || std::fs::read_to_string(root.join("lefthook.yml"))
            .is_ok_and(|t| t.contains("ai-cant-comment"));
    direct || framework
}

fn ci_runs(root: &Path) -> bool {
    std::fs::read_dir(root.join(".github/workflows")).is_ok_and(|rd| {
        rd.flatten().any(|e| {
            std::fs::read_to_string(e.path()).is_ok_and(|t| {
                t.contains("ai-cant-comment check") || t.contains("/ai-cant-comment@")
            })
        })
    })
}

pub fn user_level_claude_hooks() -> Option<PathBuf> {
    let mut files = crate::protect::claude_user_settings();
    for dir in managed_dirs() {
        files.push(dir.join("managed-settings.json"));
        if let Ok(rd) = std::fs::read_dir(dir.join("managed-settings.d")) {
            files.extend(rd.flatten().map(|e| e.path()));
        }
    }
    files
        .into_iter()
        .find(|p| std::fs::read_to_string(p).is_ok_and(|t| t.contains("hook claude pre-tool-use")))
}

fn local_hooks_path(root: &Path) -> Option<String> {
    let out = crate::git::git(root, &["config", "--local", "--get", "core.hooksPath"]).ok()?;
    let v = String::from_utf8_lossy(&out).trim().to_owned();
    if v.is_empty() {
        None
    } else {
        Some(v)
    }
}

pub fn global_hooks_running_ai_cant_comment(root: &Path) -> Option<PathBuf> {
    if local_hooks_path(root).is_some() {
        return None;
    }
    let dir = crate::protect::global_hooks_path()?;
    let t = std::fs::read_to_string(dir.join("pre-commit")).ok()?;
    if t.contains("ai-cant-comment check") {
        Some(dir)
    } else {
        None
    }
}

pub const HOOK_NAMES: &[&str] = &[
    "applypatch-msg",
    "pre-applypatch",
    "post-applypatch",
    "pre-commit",
    "pre-merge-commit",
    "prepare-commit-msg",
    "commit-msg",
    "post-commit",
    "pre-rebase",
    "post-checkout",
    "post-merge",
    "pre-push",
    "pre-receive",
    "update",
    "proc-receive",
    "post-receive",
    "post-update",
    "reference-transaction",
    "push-to-checkout",
    "pre-auto-gc",
    "post-rewrite",
    "sendemail-validate",
    "post-index-change",
];

#[derive(Clone, Copy, PartialEq)]
pub enum IfMissing {
    Block,
    Warn,
}

const GIT_HOOK_TEMPLATE: &str = r#"#!/bin/sh
hook=${0##*/}
if [ "$hook" = pre-commit ]; then
  if command -v @CMD@ >/dev/null 2>&1; then
    @CMD@ check --staged --interactive || exit 1
  else
@MISSING@
  fi
fi
common=$(git rev-parse --git-common-dir 2>/dev/null) || exit 0
repo_hook="$common/hooks/$hook"
if [ -f "$repo_hook" ] && [ -x "$repo_hook" ] && [ ! "$repo_hook" -ef "$0" ]; then
  exec "$repo_hook" "$@"
fi
exit 0
"#;

pub fn git_hook_stub(cmd: &str, if_missing: IfMissing) -> String {
    let missing = match if_missing {
        IfMissing::Block => format!(
            "    echo \"ai-cant-comment: '{cmd}' was not found on PATH, so this commit was stopped. Install it and commit again.\" >&2\n    exit 1"
        ),
        IfMissing::Warn => format!("    echo \"ai-cant-comment: '{cmd}' was not found on PATH; comments were not checked\" >&2"),
    };
    GIT_HOOK_TEMPLATE
        .replace("@MISSING@", &missing)
        .replace("@CMD@", cmd)
}

pub fn claude_settings_json(cmd: &str) -> Result<String> {
    let dir = tempfile_dir()?;
    let p = dir.join("settings.json");
    merge_claude_settings(&p, cmd)?;
    let out = std::fs::read_to_string(&p)?;
    drop(std::fs::remove_dir_all(&dir));
    Ok(out)
}

fn tempfile_dir() -> Result<PathBuf> {
    let d = std::env::temp_dir().join(format!(
        "ai-cant-comment-{}-{}",
        std::process::id(),
        crate::state::now()
    ));
    std::fs::create_dir_all(&d)?;
    Ok(d)
}

#[derive(Clone, Copy, PartialEq)]
pub enum Layout {
    Home,
    Chezmoi,
}

pub struct DotfilesArgs {
    pub dir: PathBuf,
    pub layout: Layout,
    pub hooks_dir: String,
    pub if_missing: IfMissing,
    pub no_claude: bool,
    pub no_git_hooks: bool,
    pub command: String,
}

fn chezmoi_name(rel: &str, executable: bool) -> PathBuf {
    let parts: Vec<&str> = rel.split('/').filter(|p| !p.is_empty()).collect();
    let n = parts.len();
    let mut out = PathBuf::new();
    for (i, p) in parts.iter().enumerate() {
        let mut name = match p.strip_prefix('.') {
            Some(rest) => format!("dot_{rest}"),
            None => p.to_string(),
        };
        if i + 1 == n && executable {
            name = format!("executable_{name}");
        }
        out.push(name);
    }
    out
}

fn existing_chezmoi_dir(dir: &Path, want: &Path) -> PathBuf {
    let mut cur = dir.to_path_buf();
    for comp in want {
        let name = comp.to_string_lossy().to_string();
        let candidates = [
            name.clone(),
            format!("private_{name}"),
            format!("exact_{name}"),
            format!("private_exact_{name}"),
            format!("exact_private_{name}"),
        ];
        let found = candidates.iter().map(|c| cur.join(c)).find(|p| p.is_dir());
        cur = found.unwrap_or_else(|| cur.join(&name));
    }
    cur
}

fn put(path: &Path, content: &str, executable: bool, ours: &str) -> Result<&'static str> {
    let status = match std::fs::read_to_string(path) {
        Ok(cur) if cur == content => "same  ",
        Ok(cur) if cur.contains(ours) => {
            std::fs::write(path, content)?;
            "update"
        }
        Ok(_) => return Ok("keep  "),
        Err(_) => {
            crate::state::ensure_parent(path)?;
            std::fs::write(path, content)?;
            "wrote "
        }
    };
    #[cfg(unix)]
    if executable && status != "keep  " {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))?;
    }
    Ok(status)
}

pub fn dotfiles(a: &DotfilesArgs) -> Result<u8> {
    let dir = &a.dir;
    std::fs::create_dir_all(dir)?;
    let chez = a.layout == Layout::Chezmoi;
    let hooks_rel = a
        .hooks_dir
        .trim_start_matches("~/")
        .trim_matches('/')
        .to_owned();
    if Path::new(&hooks_rel).is_absolute() || hooks_rel.split('/').any(|c| c == "..") {
        anyhow::bail!("--hooks-dir must be relative to $HOME, e.g. .config/git/hooks");
    }
    let place = |rel: &str, exec: bool| -> PathBuf {
        if chez {
            let named = chezmoi_name(rel, exec);
            let parent = named
                .parent()
                .map_or_else(|| dir.clone(), |p| existing_chezmoi_dir(dir, p));
            named.file_name().map_or(parent.clone(), |n| parent.join(n))
        } else {
            dir.join(rel)
        }
    };
    let mut kept = Vec::new();

    let cfgp = place(".config/ai-cant-comment/config.toml", false);
    let st = if cfgp.exists() {
        "keep  "
    } else {
        put(&cfgp, GLOBAL_CONFIG_TEMPLATE, false, "")?
    };
    println!("{st} {}", cfgp.display());

    if !a.no_git_hooks {
        let stub = git_hook_stub(&a.command, a.if_missing);
        let mut counts = std::collections::BTreeMap::new();
        for h in HOOK_NAMES {
            let p = place(&format!("{hooks_rel}/{h}"), true);
            let st = put(&p, &stub, true, "check --staged --interactive")?;
            if st == "keep  " {
                kept.push(p.clone());
            }
            *counts.entry(st).or_insert(0) += 1;
        }
        let summary: Vec<String> = counts
            .iter()
            .map(|(k, v)| format!("{} {v}", k.trim()))
            .collect();
        let hook_file = place(&format!("{hooks_rel}/pre-commit"), true);
        println!(
            "hooks  {} ({})",
            hook_file.parent().unwrap_or(&hook_file).display(),
            summary.join(", ")
        );
    }

    if !a.no_claude {
        let cdir = if chez {
            existing_chezmoi_dir(dir, Path::new("dot_claude"))
        } else {
            dir.join(".claude")
        };
        let templated = std::fs::read_dir(&cdir).is_ok_and(|rd| {
            rd.flatten()
                .map(|e| e.file_name().to_string_lossy().to_string())
                .any(|n| n.contains("settings.json") && n != "settings.json")
        });
        if templated {
            println!("note   {} has a templated or modify_ settings file; add these hooks to it yourself:\n{}", cdir.display(), claude_settings_json(&a.command)?);
        } else {
            let p = cdir.join("settings.json");
            let changed = merge_claude_settings(&p, &a.command)?;
            println!(
                "{} {}",
                if changed { "wrote " } else { "same  " },
                p.display()
            );
        }
    }
    for k in &kept {
        println!(
            "keep   {} (already exists and is not a ai-cant-comment hook; merge it by hand)",
            k.display()
        );
    }
    println!();
    println!("next steps:");
    println!("  1. git config --global core.hooksPath '~/{hooks_rel}'   (or put it in your dotfiles gitconfig: [core] hooksPath = ~/{hooks_rel})");
    if chez {
        println!("  2. chezmoi apply");
    } else {
        println!("  2. link the files into $HOME, e.g. stow -d <dotfiles> -t ~ <package>");
    }
    println!("  3. make sure `{}` is installed on each machine, then run `ai-cant-comment doctor` in a repository", a.command);
    Ok(0)
}

#[derive(Clone, Copy)]
pub enum PrintWhat {
    ClaudeSettings,
    GlobalConfig,
    GitHook,
    HookNames,
}

pub fn print(what: PrintWhat, cmd: &str, if_missing: IfMissing) -> Result<u8> {
    match what {
        PrintWhat::ClaudeSettings => print!("{}", claude_settings_json(cmd)?),
        PrintWhat::GlobalConfig => print!("{GLOBAL_CONFIG_TEMPLATE}"),
        PrintWhat::GitHook => print!("{}", git_hook_stub(cmd, if_missing)),
        PrintWhat::HookNames => HOOK_NAMES.iter().for_each(|h| println!("{h}")),
    }
    Ok(0)
}

pub const GLOBAL_CONFIG_TEMPLATE: &str = r#"enabled = true
only_repos = []
skip_repos = []
allow_doc_comments = false
allow_docstrings = false
grant_token = "allow-comments"
grant_ttl_minutes = 120
exclude = []
allow_patterns = []
disable_pragmas = []

[languages]
"#;

const CONFIG_TEMPLATE: &str = r#"allow_doc_comments = false
allow_docstrings = false
grant_token = "allow-comments"
grant_ttl_minutes = 120
exclude = [
  "**/node_modules/**",
  "**/vendor/**",
  "**/third_party/**",
  "**/dist/**",
  "**/build/**",
  "**/target/**",
  "**/*.min.js",
  "**/*.min.css",
  "**/*.generated.*",
  "**/*.pb.go",
  "**/*_pb2.py",
  ".ai-cant-comment.toml",
]
allow_patterns = []
disable_pragmas = []

[languages]
"#;

const GITHUB_WORKFLOW: &str = r"name: ai-cant-comment
on:
  pull_request:
permissions:
  contents: read
jobs:
  ai-cant-comment:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
        with:
          fetch-depth: 0
      - uses: naitokosuke/ai-cant-comment@main
";
