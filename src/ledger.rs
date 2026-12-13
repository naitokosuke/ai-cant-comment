use anyhow::{Context, Result};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

const HEADER: &str = "# ai-cant-comment ledger: comments a human approved. Managed by `ai-cant-comment`; do not let agents edit this file.";

pub fn path_key(rel: &Path) -> String {
    rel.to_string_lossy().replace('\\', "/")
}

pub fn fingerprint(rel: &Path, normalized_text: &str) -> String {
    let mut h = Sha256::new();
    h.update(path_key(rel).as_bytes());
    h.update([0u8]);
    h.update(normalized_text.as_bytes());
    let d = h.finalize();
    d.iter().take(8).fold(String::new(), |mut s, b| {
        _ = write!(s, "{b:02x}");
        s
    })
}

pub fn preview(text: &str, max: usize) -> String {
    let one = crate::extract::normalize(text);
    if one.chars().count() <= max {
        one
    } else {
        let mut s: String = one.chars().take(max.saturating_sub(1)).collect();
        s.push('…');
        s
    }
}

#[derive(Debug, Default)]
pub struct Ledger {
    pub path: PathBuf,
    pub entries: BTreeMap<(String, String), String>,
}

impl Ledger {
    pub fn load(path: &Path) -> Result<Ledger> {
        let mut entries = BTreeMap::new();
        if path.is_file() {
            let text = std::fs::read_to_string(path)
                .with_context(|| format!("reading {}", path.display()))?;
            for line in text.lines() {
                if line.starts_with('#') || line.trim().is_empty() {
                    continue;
                }
                let mut parts = line.splitn(3, '\t');
                let (Some(hash), Some(file)) = (parts.next(), parts.next()) else {
                    continue;
                };
                let pv = parts.next().unwrap_or("").to_owned();
                entries.insert((file.to_owned(), hash.to_owned()), pv);
            }
        }
        Ok(Ledger {
            path: path.to_path_buf(),
            entries,
        })
    }

    pub fn contains(&self, rel: &Path, hash: &str) -> bool {
        self.entries.contains_key(&(path_key(rel), hash.to_owned()))
    }

    pub fn add(&mut self, rel: &Path, hash: &str, text: &str) -> bool {
        self.entries
            .insert(
                (path_key(rel), hash.to_owned()),
                preview(text, 80).replace('\t', " "),
            )
            .is_none()
    }

    pub fn save(&self) -> Result<()> {
        let mut out = String::from(HEADER);
        out.push('\n');
        for ((file, hash), pv) in &self.entries {
            _ = writeln!(out, "{hash}\t{file}\t{pv}");
        }
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).ok();
        }
        std::fs::write(&self.path, out).with_context(|| format!("writing {}", self.path.display()))
    }
}
