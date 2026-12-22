use crate::config::{self, Config};
use ignore::{DirEntry, WalkBuilder};
use std::path::Path;

fn builder(path: &Path, respect_gitignore: bool, follow_links: bool) -> WalkBuilder {
    let mut b = WalkBuilder::new(path);
    b.standard_filters(false)
        .git_ignore(respect_gitignore)
        .git_exclude(respect_gitignore)
        .git_global(respect_gitignore)
        .parents(respect_gitignore)
        .require_git(true)
        .follow_links(follow_links);
    b
}

pub fn walk(cfg: &Config, root: &Path, path: &Path, follow_links: bool) -> ignore::Walk {
    let mut b = builder(path, cfg.raw.respect_gitignore, follow_links);
    let cfg = cfg.clone();
    let root = root.to_path_buf();
    b.filter_entry(move |e: &DirEntry| {
        if !e.file_type().is_some_and(|t| t.is_dir()) {
            return true;
        }
        let abs = if e.path().is_absolute() {
            e.path().to_path_buf()
        } else {
            std::fs::canonicalize(e.path()).unwrap_or_else(|_| e.path().to_path_buf())
        };
        !cfg.is_excluded_dir(&config::key(&root, &abs))
    });
    b.build()
}

pub fn is_ignored(cfg: &Config, root: &Path, path: &Path) -> bool {
    if !cfg.raw.respect_gitignore {
        return false;
    }
    let base = if path.starts_with(root) {
        root
    } else {
        path.ancestors().last().unwrap_or(path)
    };
    let Ok(rel) = path.strip_prefix(base) else {
        return false;
    };
    builder(base, true, false)
        .build_matchers()
        .pop()
        .is_some_and(|mut m| m.matched(rel, false).is_ignore())
}
