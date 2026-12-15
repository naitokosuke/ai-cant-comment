use crate::config::{self, Config};
use anyhow::{Context, Result};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

pub struct InitArgs {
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

pub fn init(a: &InitArgs) -> Result<u8> {
    if a.managed {
        return init_managed(&a.command);
    }
    let cfgp = config::global_config_path().context("HOME is not set")?;
    if cfgp.exists() {
        println!("skip   {} (already exists)", cfgp.display());
    } else {
        crate::state::ensure_parent(&cfgp)?;
        std::fs::write(&cfgp, GLOBAL_CONFIG_TEMPLATE)?;
        println!("wrote  {}", cfgp.display());
    }
    let p = crate::protect::claude_user_dirs()
        .into_iter()
        .next()
        .context("HOME is not set")?
        .join("settings.json");
    let changed = merge_claude_settings(&p, &a.command)?;
    println!(
        "{}  {}",
        if changed { "wrote " } else { "skip  " },
        p.display()
    );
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
    println!("directory: {}", root.display());
    match Config::load() {
        Ok(c) => {
            line(true, format!("global config: {}", global_config_desc()));
            match c.off_for(root) {
                Some(why) => println!("info ai-cant-comment is OFF here: {why}"),
                None => println!("info ai-cant-comment is ON here"),
            }
        }
        Err(e) => line(false, format!("global config: {e:#}")),
    }
    let on_path = std::env::var_os("PATH")
        .is_some_and(|p| std::env::split_paths(&p).any(|d| d.join("ai-cant-comment").is_file()));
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
    for ev in [
        "PreToolUse",
        "UserPromptSubmit",
        "Stop",
        "ConfigChange",
        "SessionStart",
    ] {
        let found = claude_files.iter().any(|p| {
            std::fs::read_to_string(p)
                .ok()
                .and_then(|t| serde_json::from_str::<Value>(&t).ok())
                .and_then(|v| v.get("hooks")?.get(ev).cloned())
                .is_some_and(|e| e.to_string().contains("hook claude"))
        });
        line(found, format!("Claude Code {ev} hook configured"));
    }
    let sd = crate::state::state_dir();
    let writable = std::fs::create_dir_all(&sd).is_ok();
    line(writable, format!("grant store writable: {}", sd.display()));
    println!(
        "info grant store vs agent shells: {}",
        grant_store_protection(&claude_files, &sd)
    );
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
    pub no_claude: bool,
    pub command: String,
}

fn chezmoi_name(rel: &str) -> PathBuf {
    rel.split('/')
        .filter(|p| !p.is_empty())
        .map(|p| match p.strip_prefix('.') {
            Some(rest) => format!("dot_{rest}"),
            None => p.to_owned(),
        })
        .collect()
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

pub fn dotfiles(a: &DotfilesArgs) -> Result<u8> {
    let dir = &a.dir;
    std::fs::create_dir_all(dir)?;
    let chez = a.layout == Layout::Chezmoi;
    let place = |rel: &str| -> PathBuf {
        if chez {
            let named = chezmoi_name(rel);
            let parent = named
                .parent()
                .map_or_else(|| dir.clone(), |p| existing_chezmoi_dir(dir, p));
            named.file_name().map_or(parent.clone(), |n| parent.join(n))
        } else {
            dir.join(rel)
        }
    };

    let cfgp = place(".config/ai-cant-comment/config.toml");
    let st = if cfgp.exists() {
        "keep  "
    } else {
        crate::state::ensure_parent(&cfgp)?;
        std::fs::write(&cfgp, GLOBAL_CONFIG_TEMPLATE)?;
        "wrote "
    };
    println!("{st} {}", cfgp.display());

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
    println!();
    println!("next steps:");
    if chez {
        println!("  1. chezmoi apply");
    } else {
        println!("  1. link the files into $HOME, e.g. stow -d <dotfiles> -t ~ <package>");
    }
    println!(
        "  2. make sure `{}` is installed on each machine, then run `ai-cant-comment doctor`",
        a.command
    );
    Ok(0)
}

#[derive(Clone, Copy)]
pub enum PrintWhat {
    ClaudeSettings,
    GlobalConfig,
}

pub fn print(what: PrintWhat, cmd: &str) -> Result<u8> {
    match what {
        PrintWhat::ClaudeSettings => print!("{}", claude_settings_json(cmd)?),
        PrintWhat::GlobalConfig => print!("{GLOBAL_CONFIG_TEMPLATE}"),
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
max_scan_files = 20000
exclude = []
allow_patterns = []
disable_pragmas = []

[languages]
"#;
