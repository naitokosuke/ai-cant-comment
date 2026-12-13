use crate::config::Config;
use crate::extract::{self, Comment, Kind};
use crate::lang::Lang;
use crate::ledger::{self, Ledger};
use serde::Serialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(tag = "status", content = "reason", rename_all = "snake_case")]
pub enum Status {
    Violation,
    Pragma(String),
    AllowedKind(String),
    Approved,
}

#[derive(Clone, Debug, Serialize)]
pub struct Finding {
    pub path: PathBuf,
    pub lang: &'static str,
    pub fingerprint: String,
    #[serde(flatten)]
    pub comment: Comment,
    #[serde(flatten)]
    pub status: Status,
}

impl Finding {
    pub fn is_violation(&self) -> bool {
        self.status == Status::Violation
    }
}

pub fn diff_new<'a>(old: &[Comment], new: &'a [Comment]) -> Vec<&'a Comment> {
    let mut pool: HashMap<String, usize> = HashMap::new();
    for c in old {
        *pool.entry(c.normalized()).or_default() += 1;
    }
    let mut out = Vec::new();
    for c in new {
        let key = c.normalized();
        match pool.get_mut(&key) {
            Some(n) if *n > 0 => *n -= 1,
            _ => out.push(c),
        }
    }
    out
}

pub fn detect_lang(cfg: &Config, rel: &Path, content: &str) -> Option<Lang> {
    Lang::detect(rel, Some(content), &cfg.raw.languages)
}

pub fn analyze(
    cfg: &Config,
    rel: &Path,
    old_src: Option<&str>,
    new_src: &str,
    ledger: &Ledger,
) -> Vec<Finding> {
    if !cfg.enabled
        || !cfg.is_checked(rel)
        || new_src.len() > cfg.raw.max_file_bytes
        || new_src.contains('\0')
    {
        return vec![];
    }
    let Some(lang) = detect_lang(cfg, rel, new_src) else {
        return vec![];
    };
    let new_comments = extract::extract(lang, new_src);
    let old_comments = match old_src {
        Some(o) if !o.contains('\0') => extract::extract(lang, o),
        _ => vec![],
    };
    let added = diff_new(&old_comments, &new_comments);
    added
        .into_iter()
        .map(|c| classify(cfg, rel, lang, c, ledger))
        .collect()
}

pub fn classify(cfg: &Config, rel: &Path, lang: Lang, c: &Comment, ledger: &Ledger) -> Finding {
    let fp = ledger::fingerprint(rel, &c.normalized());
    let status = if let Some(p) = cfg.pragma_match(&c.body(), c.line, c.start) {
        Status::Pragma(p)
    } else if c.kind == Kind::Doc && cfg.raw.allow_doc_comments {
        Status::AllowedKind("allow_doc_comments".into())
    } else if c.kind == Kind::Docstring && cfg.raw.allow_docstrings {
        Status::AllowedKind("allow_docstrings".into())
    } else if ledger.contains(rel, &fp) {
        Status::Approved
    } else {
        Status::Violation
    };
    Finding {
        path: rel.to_path_buf(),
        lang: lang.name(),
        fingerprint: fp,
        comment: c.clone(),
        status,
    }
}

pub fn all_comments(cfg: &Config, rel: &Path, src: &str, ledger: &Ledger) -> Vec<Finding> {
    analyze(cfg, rel, None, src, ledger)
}
