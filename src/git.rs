use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Clone, Debug)]
pub enum Mode {
    Staged,
    Worktree,
    Base(String),
}

#[derive(Clone, Debug)]
pub struct Change {
    pub old_path: Option<String>,
    pub path: String,
}

pub fn git(root: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .with_context(|| "failed to run git")?;
    if !out.status.success() {
        bail!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(out.stdout)
}

fn git_ok(root: &Path, args: &[&str]) -> bool {
    Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .is_ok_and(|o| o.status.success())
}

pub fn toplevel(dir: &Path) -> Option<PathBuf> {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["rev-parse", "--show-toplevel"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    Some(PathBuf::from(String::from_utf8_lossy(&out.stdout).trim()))
}

pub fn has_head(root: &Path) -> bool {
    git_ok(root, &["rev-parse", "--verify", "--quiet", "HEAD"])
}

fn parse_name_status(raw: &[u8]) -> Vec<Change> {
    let toks: Vec<String> = raw
        .split(|b| *b == 0)
        .filter(|t| !t.is_empty())
        .map(|t| String::from_utf8_lossy(t).into_owned())
        .collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < toks.len() {
        let st = &toks[i];
        let c = st.chars().next().unwrap_or(' ');
        if (c == 'R' || c == 'C') && i + 2 < toks.len() {
            out.push(Change {
                old_path: Some(toks[i + 1].clone()),
                path: toks[i + 2].clone(),
            });
            i += 3;
        } else if i + 1 < toks.len() {
            let p = toks[i + 1].clone();
            match c {
                'A' => out.push(Change {
                    old_path: None,
                    path: p,
                }),
                'D' => {}
                _ => out.push(Change {
                    old_path: Some(p.clone()),
                    path: p,
                }),
            }
            i += 2;
        } else {
            break;
        }
    }
    out
}

pub struct Snapshot {
    pub root: PathBuf,
    pub mode: Mode,
    old_rev: Option<String>,
}

impl Snapshot {
    pub fn new(root: &Path, mode: Mode) -> Result<Snapshot> {
        let old_rev = match &mode {
            Mode::Staged | Mode::Worktree => {
                if has_head(root) {
                    Some("HEAD".to_owned())
                } else {
                    None
                }
            }
            Mode::Base(r) => {
                let mb = git(root, &["merge-base", r, "HEAD"]).with_context(|| {
                    format!("cannot find merge-base of {r} and HEAD (fetch with enough depth?)")
                })?;
                Some(String::from_utf8_lossy(&mb).trim().to_owned())
            }
        };
        Ok(Snapshot {
            root: root.to_path_buf(),
            mode,
            old_rev,
        })
    }

    pub fn changes(&self) -> Result<Vec<Change>> {
        let mut changes = match (&self.mode, &self.old_rev) {
            (Mode::Staged, Some(_)) => parse_name_status(&git(
                &self.root,
                &[
                    "diff",
                    "--cached",
                    "--name-status",
                    "-z",
                    "-M",
                    "--no-ext-diff",
                    "HEAD",
                ],
            )?),
            (Mode::Staged, None) => parse_name_status(
                &git(
                    &self.root,
                    &[
                        "diff",
                        "--cached",
                        "--name-status",
                        "-z",
                        "--no-ext-diff",
                        "--root",
                    ],
                )
                .or_else(|_| {
                    let files = git(&self.root, &["ls-files", "-z", "--cached"])?;
                    let mut v = Vec::new();
                    for f in files.split(|b| *b == 0).filter(|f| !f.is_empty()) {
                        v.extend_from_slice(b"A\0");
                        v.extend_from_slice(f);
                        v.push(0);
                    }
                    Ok::<Vec<u8>, anyhow::Error>(v)
                })?,
            ),
            (Mode::Worktree, Some(_)) => parse_name_status(&git(
                &self.root,
                &["diff", "--name-status", "-z", "-M", "--no-ext-diff", "HEAD"],
            )?),
            (Mode::Worktree, None) => {
                let files = git(&self.root, &["ls-files", "-z", "--cached"])?;
                files
                    .split(|b| *b == 0)
                    .filter(|f| !f.is_empty())
                    .map(|f| Change {
                        old_path: None,
                        path: String::from_utf8_lossy(f).into_owned(),
                    })
                    .collect()
            }
            (Mode::Base(_), Some(mb)) => parse_name_status(&git(
                &self.root,
                &[
                    "diff",
                    "--name-status",
                    "-z",
                    "-M",
                    "--no-ext-diff",
                    mb,
                    "HEAD",
                ],
            )?),
            (Mode::Base(_), None) => vec![],
        };
        if let Mode::Worktree = self.mode {
            let untracked = git(
                &self.root,
                &["ls-files", "--others", "--exclude-standard", "-z"],
            )?;
            for f in untracked.split(|b| *b == 0).filter(|f| !f.is_empty()) {
                changes.push(Change {
                    old_path: None,
                    path: String::from_utf8_lossy(f).into_owned(),
                });
            }
        }
        Ok(changes)
    }

    pub fn old_content(&self, change: &Change) -> Option<String> {
        let rev = self.old_rev.as_ref()?;
        let p = change.old_path.as_ref()?;
        let spec = format!("{rev}:{p}");
        git(&self.root, &["cat-file", "blob", &spec])
            .ok()
            .map(|b| String::from_utf8_lossy(&b).into_owned())
    }

    pub fn new_content(&self, change: &Change) -> Option<String> {
        match self.mode {
            Mode::Staged => {
                let spec = format!(":{}", change.path);
                git(&self.root, &["cat-file", "blob", &spec])
                    .ok()
                    .map(|b| String::from_utf8_lossy(&b).into_owned())
            }
            Mode::Worktree => std::fs::read(self.root.join(&change.path))
                .ok()
                .map(|b| String::from_utf8_lossy(&b).into_owned()),
            Mode::Base(_) => {
                let spec = format!("HEAD:{}", change.path);
                git(&self.root, &["cat-file", "blob", &spec])
                    .ok()
                    .map(|b| String::from_utf8_lossy(&b).into_owned())
            }
        }
    }
}
