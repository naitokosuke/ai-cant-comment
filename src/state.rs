use anyhow::Result;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub fn state_dir() -> PathBuf {
    if let Ok(d) = std::env::var("AI_CANT_COMMENT_STATE_DIR") {
        if !d.is_empty() {
            return PathBuf::from(d);
        }
    }
    if let Ok(d) = std::env::var("XDG_STATE_HOME") {
        if !d.is_empty() {
            return PathBuf::from(d).join("ai-cant-comment");
        }
    }
    let home = std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .unwrap_or_else(|_| ".".into());
    PathBuf::from(home)
        .join(".local")
        .join("state")
        .join("ai-cant-comment")
}

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn safe_id(id: &str) -> String {
    id.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Grant {
    pub session_id: String,
    pub created_at: u64,
    pub globs: Vec<String>,
}

impl Grant {
    pub fn covers(&self, rel: &Path) -> bool {
        if self.globs.is_empty() {
            return true;
        }
        let key = crate::ledger::path_key(rel);
        self.globs.iter().any(|g| {
            let g = g.trim().trim_start_matches("./");
            if g.is_empty() {
                return false;
            }
            let pats = if g.contains('/') || g.starts_with("**") {
                vec![g.to_owned()]
            } else {
                vec![g.to_owned(), format!("**/{g}")]
            };
            pats.iter()
                .any(|p| globset::Glob::new(p).is_ok_and(|gl| gl.compile_matcher().is_match(&key)))
                || key == g
                || key.starts_with(&format!("{}/", g.trim_end_matches('/')))
        })
    }
}

pub fn strip_pasted(prompt: &str) -> Option<String> {
    let re =
        Regex::new(r#"(?s)<pasted_content id="([^"]*)">.*?</pasted_content id="([^"]*)">"#).ok()?;
    Some(re.replace_all(prompt, "").into_owned())
}

pub fn ensure_parent(p: &Path) -> std::io::Result<()> {
    match p.parent() {
        Some(d) => std::fs::create_dir_all(d),
        None => Ok(()),
    }
}

pub fn parse_grant(prompt: &str, token: &str) -> Option<Vec<String>> {
    let prompt = strip_pasted(prompt)?;
    let prompt = prompt.as_str();
    let re = Regex::new(&format!(
        r"\[\[\s*{}\s*(?::([^\]]*))?\]\]",
        regex::escape(token)
    ))
    .ok()?;
    let mut found = false;
    let mut globs = Vec::new();
    for cap in re.captures_iter(prompt) {
        found = true;
        match cap.get(1) {
            Some(m) => {
                let parts: Vec<String> = m
                    .as_str()
                    .split([',', ' '])
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(String::from)
                    .collect();
                if parts.is_empty() {
                    return Some(vec![]);
                }
                globs.extend(parts);
            }
            None => return Some(vec![]),
        }
    }
    if found {
        Some(globs)
    } else {
        None
    }
}

fn grant_path(session_id: &str) -> PathBuf {
    state_dir()
        .join("grants")
        .join(format!("{}.json", safe_id(session_id)))
}

pub fn save_grant(g: &Grant) -> Result<()> {
    let p = grant_path(&g.session_id);
    ensure_parent(&p)?;
    std::fs::write(p, serde_json::to_vec_pretty(g)?)?;
    Ok(())
}

pub fn clear_grant(session_id: &str) {
    drop(std::fs::remove_file(grant_path(session_id)));
}

pub fn load_grant(session_id: &str, ttl_minutes: u64) -> Option<Grant> {
    let data = std::fs::read(grant_path(session_id)).ok()?;
    let g: Grant = serde_json::from_slice(&data).ok()?;
    if g.session_id != session_id {
        return None;
    }
    if now().saturating_sub(g.created_at) > ttl_minutes * 60 {
        return None;
    }
    Some(g)
}

fn baseline_path(session_id: &str) -> PathBuf {
    state_dir()
        .join("baselines")
        .join(format!("{}.json", safe_id(session_id)))
}

pub fn save_baseline(session_id: &str, fps: &[String]) -> Result<()> {
    let p = baseline_path(session_id);
    ensure_parent(&p)?;
    std::fs::write(p, serde_json::to_vec(fps)?)?;
    Ok(())
}

pub fn load_baseline(session_id: &str) -> Option<Vec<String>> {
    let data = std::fs::read(baseline_path(session_id)).ok()?;
    serde_json::from_slice(&data).ok()
}
