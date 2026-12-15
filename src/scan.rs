use crate::analyze::{self, Finding};
use crate::config::{self, Config};
use std::path::{Path, PathBuf};

pub struct ScanResult {
    pub findings: Vec<Finding>,
    pub files_checked: usize,
}

impl ScanResult {
    pub fn violations(&self) -> Vec<&Finding> {
        self.findings.iter().filter(|f| f.is_violation()).collect()
    }
}

pub fn scan_paths(cfg: &Config, root: &Path, paths: &[PathBuf]) -> ScanResult {
    let mut findings = Vec::new();
    let mut files = 0;
    let mut stack: Vec<PathBuf> = paths.to_vec();
    while let Some(p) = stack.pop() {
        if p.is_dir() {
            let abs = std::fs::canonicalize(&p).unwrap_or_else(|_| p.clone());
            if !paths.contains(&p) && cfg.is_excluded_dir(&config::key(root, &abs)) {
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
        let key = config::key(root, &abs);
        let key = if key.is_absolute() { p.clone() } else { key };
        let Ok(bytes) = std::fs::read(&p) else {
            continue;
        };
        let src = String::from_utf8_lossy(&bytes);
        files += 1;
        findings.append(&mut analyze::all_comments(cfg, &key, &src));
    }
    findings.sort_by(|a, b| (&a.path, a.comment.line).cmp(&(&b.path, b.comment.line)));
    ScanResult {
        findings,
        files_checked: files,
    }
}
