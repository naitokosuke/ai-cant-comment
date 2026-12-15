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

fn targets() -> Vec<PathBuf> {
    let mut t = Vec::new();
    if let Some(d) = config::global_config_dir() {
        t.push(d);
    }
    t.extend(claude_user_settings());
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
