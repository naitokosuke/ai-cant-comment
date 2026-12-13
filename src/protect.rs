use crate::config;
use std::path::{Path, PathBuf};

pub fn claude_user_dirs() -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Some(d) = std::env::var_os("CLAUDE_CONFIG_DIR").filter(|d| !d.is_empty()) {
        v.push(config::expand_tilde(&d.to_string_lossy()));
    }
    if let Some(h) = config::home() {
        v.push(h.join(".claude"));
    }
    v
}

pub fn claude_user_settings() -> Vec<PathBuf> {
    let mut v = Vec::new();
    for d in claude_user_dirs() {
        v.push(d.join("settings.json"));
        v.push(d.join("settings.local.json"));
    }
    v
}

pub fn global_hooks_path() -> Option<PathBuf> {
    let out = std::process::Command::new("git")
        .args(["config", "--global", "--get", "core.hooksPath"])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    let v = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    if !out.status.success() || v.is_empty() {
        return None;
    }
    let p = config::expand_tilde(&v);
    if p.is_absolute() {
        Some(p)
    } else {
        None
    }
}

pub fn gitconfig_files() -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Some(p) = std::env::var_os("GIT_CONFIG_GLOBAL").filter(|p| !p.is_empty()) {
        v.push(PathBuf::from(p));
    }
    if let Some(h) = config::home() {
        v.push(h.join(".gitconfig"));
    }
    if let Some(x) = config::xdg_config_home() {
        v.push(x.join("git").join("config"));
    }
    v
}

fn targets() -> Vec<PathBuf> {
    let mut t = Vec::new();
    if let Some(d) = config::global_config_dir() {
        t.push(d);
    }
    t.extend(claude_user_settings());
    if let Some(h) = global_hooks_path() {
        t.push(h);
    }
    t.push(crate::state::state_dir());
    t.extend(crate::setup::managed_dirs());
    with_real_paths(t)
}

pub fn with_real_paths(paths: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for p in paths {
        if let Ok(c) = std::fs::canonicalize(&p) {
            if c != p {
                out.push(c);
            }
        }
        out.push(p);
    }
    out
}

pub fn global_target(raw: &Path, real: &Path) -> Option<PathBuf> {
    targets()
        .into_iter()
        .find(|t| raw.starts_with(t) || real.starts_with(t))
}

const GITCONFIG_NAMES: &[&str] = &[
    ".gitconfig",
    "dot_gitconfig",
    "dot_gitconfig.tmpl",
    "gitconfig",
    "private_dot_gitconfig",
    "private_dot_gitconfig.tmpl",
];

pub fn is_gitconfig(raw: &Path, real: &Path) -> bool {
    let by_name = |p: &Path| {
        let name = p
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let parent = p
            .parent()
            .and_then(|d| d.file_name())
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        GITCONFIG_NAMES.contains(&name.as_str())
            || ((name == "config" || name == "config.tmpl")
                && (parent == "git" || parent == "private_git"))
    };
    if by_name(raw) || by_name(real) {
        return true;
    }
    let known = with_real_paths(gitconfig_files());
    known.iter().any(|k| k == raw || k == real)
}

pub fn gitconfig_sensitive(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut section = String::new();
    for line in text.lines() {
        let mut l = line.trim();
        if l.starts_with('[') {
            section = l
                .trim_start_matches('[')
                .split(']')
                .next()
                .unwrap_or("")
                .trim()
                .to_lowercase();
            if section.starts_with("include") {
                out.push(format!("[{section}]"));
            }
            l = l.split_once(']').map_or("", |(_, r)| r.trim());
            if l.is_empty() {
                continue;
            }
        }
        let key = l.split('=').next().unwrap_or("").trim().to_lowercase();
        if key == "hookspath" || (section.starts_with("include") && key == "path") {
            out.push(format!(
                "{section}.{}",
                l.split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ")
                    .to_lowercase()
            ));
        }
        if l.to_lowercase().contains("hookspath") && key != "hookspath" {
            out.push(l.to_lowercase());
        }
    }
    out.sort();
    out
}

pub fn gitconfig_change_is_sensitive(old: Option<&str>, new: &str) -> bool {
    gitconfig_sensitive(old.unwrap_or("")) != gitconfig_sensitive(new)
}
