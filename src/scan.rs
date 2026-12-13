use crate::analyze::{self, Finding};
use crate::config::Config;
use crate::git::{Mode, Snapshot};
use crate::ledger::Ledger;
use anyhow::Result;
use std::path::{Path, PathBuf};

pub struct ScanResult {
    pub findings: Vec<Finding>,
    pub files_checked: usize,
    pub errors: Vec<String>,
}

impl ScanResult {
    pub fn violations(&self) -> Vec<&Finding> {
        self.findings.iter().filter(|f| f.is_violation()).collect()
    }
}

pub fn scan_git(cfg: &Config, mode: Mode, ledger: &Ledger) -> Result<ScanResult> {
    let git_root = crate::git::toplevel(&cfg.root).unwrap_or_else(|| cfg.root.clone());
    let snap = Snapshot::new(&git_root, mode)?;
    let mut findings = Vec::new();
    let mut errors = Vec::new();
    let mut files = 0;
    for ch in snap.changes()? {
        let abs = git_root.join(&ch.path);
        let rel = cfg.rel(&abs);
        if rel.is_absolute() {
            continue;
        }
        let Some(new) = snap.new_content(&ch) else { continue };
        let old = snap.old_content(&ch);
        match analyze::analyze(cfg, &rel, old.as_deref(), &new, ledger) {
            Ok(mut f) => {
                files += 1;
                findings.append(&mut f);
            }
            Err(e) => errors.push(format!("{}: {e}", rel.display())),
        }
    }
    findings.sort_by(|a, b| (&a.path, a.comment.line).cmp(&(&b.path, b.comment.line)));
    Ok(ScanResult { findings, files_checked: files, errors })
}

pub fn scan_paths(cfg: &Config, paths: &[PathBuf], ledger: &Ledger) -> Result<ScanResult> {
    let mut findings = Vec::new();
    let mut errors = Vec::new();
    let mut files = 0;
    let mut stack: Vec<PathBuf> = paths.to_vec();
    while let Some(p) = stack.pop() {
        if p.is_dir() {
            if p.file_name().map(|n| n == ".git").unwrap_or(false) {
                continue;
            }
            if let Ok(rd) = std::fs::read_dir(&p) {
                for e in rd.flatten() {
                    stack.push(e.path());
                }
            }
            continue;
        }
        let abs = std::fs::canonicalize(&p).unwrap_or(p.clone());
        let rel = cfg.rel(&abs);
        let rel = if rel.is_absolute() { p.clone() } else { rel };
        let Ok(bytes) = std::fs::read(&p) else { continue };
        let src = String::from_utf8_lossy(&bytes);
        match analyze::all_comments(cfg, &rel, &src, ledger) {
            Ok(mut f) => {
                files += 1;
                findings.append(&mut f);
            }
            Err(e) => errors.push(format!("{}: {e}", rel.display())),
        }
    }
    findings.sort_by(|a, b| (&a.path, a.comment.line).cmp(&(&b.path, b.comment.line)));
    Ok(ScanResult { findings, files_checked: files, errors })
}

pub fn root_for(dir: &Path) -> PathBuf {
    let d = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    crate::config::find_root(&d)
}
