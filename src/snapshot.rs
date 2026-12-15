use crate::analyze::{self, Finding};
use crate::config::{self, Config};
use crate::lang::Lang;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Stamp {
    size: u64,
    modified_secs: u64,
    modified_nanos: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Entry {
    stamp: Stamp,
    violations: Vec<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Snapshot {
    pub root: PathBuf,
    pub complete: bool,
    files: BTreeMap<String, Entry>,
}

#[derive(Debug)]
pub struct Fresh {
    pub findings: Vec<Finding>,
    pub complete: bool,
}

struct Walked {
    key: PathBuf,
    abs: PathBuf,
    stamp: Stamp,
}

fn stamp(meta: &std::fs::Metadata) -> Option<Stamp> {
    let modified = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    Some(Stamp {
        size: meta.len(),
        modified_secs: modified.as_secs(),
        modified_nanos: modified.subsec_nanos(),
    })
}

fn may_hold_code(cfg: &Config, key: &Path) -> bool {
    key.extension().is_none() || Lang::detect(key, None, &cfg.raw.languages).is_some()
}

fn walk(cfg: &Config, root: &Path) -> (Vec<Walked>, bool) {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in rd.flatten() {
            let Ok(ft) = e.file_type() else {
                continue;
            };
            let abs = e.path();
            let key = config::key(root, &abs);
            if ft.is_dir() {
                if !cfg.is_excluded_dir(&key) {
                    stack.push(abs);
                }
                continue;
            }
            if !ft.is_file() || !cfg.is_checked(&key) || !may_hold_code(cfg, &key) {
                continue;
            }
            let Some(st) = e.metadata().ok().as_ref().and_then(stamp) else {
                continue;
            };
            if usize::try_from(st.size).map_or(true, |n| n > cfg.raw.max_file_bytes) {
                continue;
            }
            if out.len() >= cfg.raw.max_scan_files {
                return (out, false);
            }
            out.push(Walked {
                key,
                abs,
                stamp: st,
            });
        }
    }
    (out, true)
}

fn violations_in(cfg: &Config, w: &Walked) -> Vec<Finding> {
    let Ok(bytes) = std::fs::read(&w.abs) else {
        return vec![];
    };
    analyze::all_comments(cfg, &w.key, &String::from_utf8_lossy(&bytes))
        .into_iter()
        .filter(Finding::is_violation)
        .collect()
}

impl Snapshot {
    pub fn take(cfg: &Config, root: &Path, previous: Option<&Snapshot>) -> Snapshot {
        let previous = previous.filter(|p| p.root == root);
        let (walked, complete) = walk(cfg, root);
        let mut files = BTreeMap::new();
        for w in walked {
            let name = analyze::path_key(&w.key);
            let reused = previous
                .and_then(|p| p.files.get(&name))
                .filter(|e| e.stamp == w.stamp)
                .cloned();
            let entry = reused.unwrap_or_else(|| Entry {
                violations: violations_in(cfg, &w)
                    .into_iter()
                    .map(|f| f.fingerprint)
                    .collect(),
                stamp: w.stamp,
            });
            files.insert(name, entry);
        }
        Snapshot {
            root: root.to_path_buf(),
            complete,
            files,
        }
    }

    pub fn fresh(&self, cfg: &Config) -> Fresh {
        let (walked, complete) = walk(cfg, &self.root);
        let mut unchanged: HashSet<&str> = HashSet::new();
        let mut changed = Vec::new();
        for w in walked {
            match self.files.get_key_value(&analyze::path_key(&w.key)) {
                Some((name, e)) if e.stamp == w.stamp => {
                    unchanged.insert(name.as_str());
                }
                _ => changed.push(w),
            }
        }
        let mut released: HashMap<&str, usize> = HashMap::new();
        for (name, entry) in &self.files {
            if unchanged.contains(name.as_str()) {
                continue;
            }
            for fp in &entry.violations {
                *released.entry(fp.as_str()).or_default() += 1;
            }
        }
        let mut findings = Vec::new();
        for w in &changed {
            for f in violations_in(cfg, w) {
                match released.get_mut(f.fingerprint.as_str()) {
                    Some(n) if *n > 0 => *n -= 1,
                    _ => findings.push(f),
                }
            }
        }
        findings.sort_by(|a, b| (&a.path, a.comment.line).cmp(&(&b.path, b.comment.line)));
        Fresh {
            findings,
            complete: complete && self.complete,
        }
    }
}

fn path(session_id: &str) -> PathBuf {
    crate::state::state_dir()
        .join("snapshots")
        .join(format!("{}.json", crate::state::safe_id(session_id)))
}

pub fn save(session_id: &str, snap: &Snapshot) -> Result<()> {
    let p = path(session_id);
    crate::state::ensure_parent(&p)?;
    let tmp = p.with_extension(format!("json.{}", std::process::id()));
    std::fs::write(&tmp, serde_json::to_vec(snap)?)?;
    std::fs::rename(&tmp, &p)?;
    prune_stale(&p);
    Ok(())
}

const STALE_AFTER_DAYS: u64 = 7;

fn prune_stale(current: &Path) {
    let Some(rd) = current.parent().and_then(|d| std::fs::read_dir(d).ok()) else {
        return;
    };
    for e in rd.flatten() {
        let stale = e
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age.as_secs() / 86_400 >= STALE_AFTER_DAYS);
        if stale && e.path() != current {
            drop(std::fs::remove_file(e.path()));
        }
    }
}

pub fn load(session_id: &str) -> Option<Snapshot> {
    let data = std::fs::read(path(session_id)).ok()?;
    serde_json::from_slice(&data).ok()
}
