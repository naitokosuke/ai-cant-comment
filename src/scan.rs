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
    for path in paths {
        for e in crate::ignored::walk(cfg, root, path, true).flatten() {
            if e.file_type().is_some_and(|t| t.is_dir()) {
                continue;
            }
            let p = e.path();
            let abs = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
            let key = config::key(root, &abs);
            let key = if key.is_absolute() {
                p.to_path_buf()
            } else {
                key
            };
            let Ok(bytes) = std::fs::read(p) else {
                continue;
            };
            let src = String::from_utf8_lossy(&bytes);
            files += 1;
            findings.append(&mut analyze::all_comments(cfg, &key, &src));
        }
    }
    findings.sort_by(|a, b| (&a.path, a.comment.line).cmp(&(&b.path, b.comment.line)));
    ScanResult {
        findings,
        files_checked: files,
    }
}
