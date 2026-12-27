use crate::analyze::{self, Finding};
use crate::config::{self, Config};
use crate::history::{self, Counts, History};
use crate::lang::Lang;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::time::{Instant, UNIX_EPOCH};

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
    #[serde(default)]
    taken_at: u64,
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

pub fn may_hold_code(cfg: &Config, key: &Path) -> bool {
    key.extension().is_none() || Lang::detect(key, None, &cfg.raw.languages).is_some()
}

fn walk(cfg: &Config, root: &Path) -> (Vec<Walked>, bool) {
    let mut out = Vec::new();
    for e in crate::ignored::walk(cfg, root, root, false).flatten() {
        if !e.file_type().is_some_and(|t| t.is_file()) {
            continue;
        }
        let key = config::key(root, e.path());
        if !cfg.is_checked(&key) || !may_hold_code(cfg, &key) {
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
            abs: e.into_path(),
            stamp: st,
        });
    }
    (out, true)
}

fn violations_in(cfg: &Config, w: &Walked) -> Vec<Finding> {
    let Ok(bytes) = std::fs::read(&w.abs) else {
        return vec![];
    };
    analyze::violations(cfg, &w.key, &String::from_utf8_lossy(&bytes))
}

struct Changed {
    file: PathBuf,
    found: Vec<Finding>,
    known: Counts,
}

impl Changed {
    fn is_explained(&self) -> bool {
        history::count(&self.found)
            .iter()
            .all(|(fingerprint, n)| self.known.get(fingerprint).is_some_and(|k| k >= n))
    }
}

fn unexplained(changed: &[Changed], gone: &HashMap<PathBuf, Counts>) -> Vec<Finding> {
    let mut moved = Counts::new();
    for (fingerprint, n) in gone.values().flatten() {
        *moved.entry(fingerprint.clone()).or_default() += n;
    }
    for c in changed {
        let found = history::count(&c.found);
        for (fingerprint, n) in &c.known {
            *moved.entry(fingerprint.clone()).or_default() +=
                n.saturating_sub(found.get(fingerprint).copied().unwrap_or(0));
        }
    }
    let mut findings = Vec::new();
    for c in changed {
        let mut known = c.known.clone();
        for f in &c.found {
            let take = |counts: &mut Counts| match counts.get_mut(&f.fingerprint) {
                Some(n) if *n > 0 => {
                    *n -= 1;
                    true
                }
                _ => false,
            };
            if !take(&mut known) && !take(&mut moved) {
                findings.push(f.clone());
            }
        }
    }
    findings
}

fn explain_from_history(
    cfg: &Config,
    root: &Path,
    since: u64,
    changed: &mut [Changed],
    gone: &mut HashMap<PathBuf, Counts>,
) -> Vec<Finding> {
    let deadline = Instant::now() + history::TIME_LIMIT;
    let mut repositories: BTreeMap<PathBuf, Option<History>> = BTreeMap::new();
    for c in changed.iter_mut().filter(|c| !c.is_explained()) {
        let Some(top) = history::repository_of(&c.file) else {
            continue;
        };
        let opened = repositories
            .entry(top.to_path_buf())
            .or_insert_with(|| History::open(cfg, root, top, since, deadline));
        if let Some(h) = opened {
            history::raise(&mut c.known, h.checked_out(cfg, root, &c.file));
        }
    }
    for (top, opened) in &mut repositories {
        let Some(h) = opened else { continue };
        let files: Vec<&Path> = changed
            .iter()
            .filter(|c| !c.is_explained() && history::repository_of(&c.file) == Some(top))
            .map(|c| c.file.as_path())
            .collect();
        if files.is_empty() {
            continue;
        }
        let mut committed = h.ever_committed(cfg, root, &files).unwrap_or_default();
        for c in changed.iter_mut() {
            history::raise(&mut c.known, committed.remove(&c.file).unwrap_or_default());
        }
    }
    let findings = unexplained(changed, gone);
    if findings.is_empty() {
        return findings;
    }
    for h in repositories.values_mut().flatten() {
        let mut sources = h.files_checked_out(root);
        for c in changed.iter_mut().filter(|c| sources.remove(&c.file)) {
            history::raise(&mut c.known, h.checked_out(cfg, root, &c.file));
        }
        for file in sources.into_iter().filter(|f| !f.exists()) {
            let counts = h.checked_out(cfg, root, &file);
            history::raise(gone.entry(file).or_default(), counts);
        }
    }
    unexplained(changed, gone)
}

impl Snapshot {
    pub fn take(cfg: &Config, root: &Path, previous: Option<&Snapshot>) -> Snapshot {
        let taken_at = crate::state::now();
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
            taken_at,
            complete,
            files,
        }
    }

    pub fn fresh(&self, cfg: &Config) -> Fresh {
        let (walked, complete) = walk(cfg, &self.root);
        let mut before: HashMap<PathBuf, Counts> = HashMap::new();
        for (name, entry) in &self.files {
            let counts = before.entry(self.root.join(name)).or_default();
            for fingerprint in &entry.violations {
                *counts.entry(fingerprint.clone()).or_default() += 1;
            }
        }
        let mut changed = Vec::new();
        for w in walked {
            let known = before.remove(&w.abs).unwrap_or_default();
            let recorded = self.files.get(&analyze::path_key(&w.key));
            if !recorded.is_some_and(|e| e.stamp == w.stamp) {
                changed.push(Changed {
                    found: violations_in(cfg, &w),
                    file: w.abs,
                    known,
                });
            }
        }
        let mut findings = unexplained(&changed, &before);
        if !findings.is_empty() {
            findings =
                explain_from_history(cfg, &self.root, self.taken_at, &mut changed, &mut before);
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
