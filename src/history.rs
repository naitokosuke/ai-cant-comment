use crate::analyze::{self, Finding};
use crate::config::{self, Config};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::OsStr;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

pub type Counts = HashMap<String, usize>;

pub const TIME_LIMIT: Duration = Duration::from_secs(10);

const REPOSITORY_ENV: [&str; 9] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_COMMON_DIR",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_NAMESPACE",
    "GIT_CONFIG_PARAMETERS",
    "GIT_CONFIG_COUNT",
];

pub fn count(findings: &[Finding]) -> Counts {
    let mut counts = Counts::new();
    for f in findings {
        *counts.entry(f.fingerprint.clone()).or_default() += 1;
    }
    counts
}

pub fn raise(counts: &mut Counts, at_least: Counts) {
    for (fingerprint, n) in at_least {
        let current = counts.entry(fingerprint).or_default();
        *current = n.max(*current);
    }
}

pub fn repository_of(file: &Path) -> Option<&Path> {
    file.ancestors().skip(1).find(|d| d.join(".git").exists())
}

fn git(top: &Path) -> Command {
    let mut c = Command::new("git");
    c.args(["-c", "core.fsmonitor=false", "-C"])
        .arg(top)
        .env(
            "GIT_CEILING_DIRECTORIES",
            top.parent().map_or(OsStr::new(""), Path::as_os_str),
        )
        .env("GIT_LITERAL_PATHSPECS", "1")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_ALLOW_PROTOCOL", "none")
        .stderr(Stdio::null());
    for name in REPOSITORY_ENV {
        c.env_remove(name);
    }
    c
}

fn output(top: &Path, args: &[&str], input: String, deadline: Instant) -> Option<String> {
    let mut child = git(top)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .ok()?;
    let mut stdin = child.stdin.take()?;
    let mut stdout = child.stdout.take()?;
    std::thread::spawn(move || stdin.write_all(input.as_bytes()));
    let (done, finished) = mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let read = stdout.read_to_end(&mut bytes).map(|_| bytes);
        drop(done.send(read));
    });
    let Ok(Ok(bytes)) = finished.recv_timeout(deadline.saturating_duration_since(Instant::now()))
    else {
        drop(child.kill());
        drop(child.wait());
        return None;
    };
    child
        .wait()
        .ok()?
        .success()
        .then(|| String::from_utf8_lossy(&bytes).into_owned())
}

struct Blobs {
    child: Child,
    requests: ChildStdin,
    replies: BufReader<ChildStdout>,
}

impl Blobs {
    fn open(top: &Path) -> Option<Blobs> {
        let mut child = git(top)
            .args(["cat-file", "--batch"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .ok()?;
        Some(Blobs {
            requests: child.stdin.take()?,
            replies: BufReader::new(child.stdout.take()?),
            child,
        })
    }

    fn read(&mut self, oid: &str) -> Option<Vec<u8>> {
        writeln!(self.requests, "{oid}").ok()?;
        self.requests.flush().ok()?;
        let mut header = String::new();
        self.replies.read_line(&mut header).ok()?;
        let size: usize = header.trim_end().rsplit_once(' ')?.1.parse().ok()?;
        let mut content = vec![0; size + 1];
        self.replies.read_exact(&mut content).ok()?;
        content.pop();
        Some(content)
    }
}

impl Drop for Blobs {
    fn drop(&mut self) {
        drop(self.child.kill());
        drop(self.child.wait());
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Made {
    Written,
    Replayed,
}

fn made_here(reflog_message: &str) -> Option<Made> {
    let (action, detail) = reflog_message
        .split_once(": ")
        .unwrap_or((reflog_message, ""));
    let verb = action.split([' ', ':']).next().unwrap_or("");
    match verb {
        "" | "branch" | "Branch" | "checkout" | "clone" | "fetch" | "remote" | "reset"
        | "update" => None,
        "am" | "cherry-pick" | "merge" | "pull" | "rebase" | "revert" => {
            let moved = ["(start)", "(finish)", "(abort)", "(reset)"]
                .iter()
                .any(|step| action.ends_with(step))
                || detail.eq_ignore_ascii_case("fast-forward")
                || detail == "forced-update"
                || detail.starts_with("storing ");
            (!moved).then_some(Made::Replayed)
        }
        _ => Some(Made::Written),
    }
}

struct Local {
    made: Made,
    parents: Vec<String>,
}

fn local_commits(top: &Path, since: u64, deadline: Instant) -> Option<HashMap<String, Local>> {
    let log = output(
        top,
        &[
            "log",
            "--walk-reflogs",
            "--all",
            "--no-show-signature",
            "--date=unix",
            "--format=%H%x00%P%x00%gD%x00%gs",
        ],
        String::new(),
        deadline,
    )?;
    if log.is_empty() {
        return None;
    }
    let mut local: HashMap<String, Local> = HashMap::new();
    for line in log.lines() {
        let mut fields = line.splitn(4, '\0');
        let (Some(oid), Some(parents), Some(selector), Some(message)) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        let at = selector
            .rsplit_once("@{")
            .and_then(|(_, t)| t.trim_end_matches('}').parse::<u64>().ok());
        if at.is_some_and(|t| t < since) {
            continue;
        }
        let Some(made) = made_here(message) else {
            continue;
        };
        let parents: Vec<String> = parents.split(' ').map(str::to_owned).collect();
        if selector.starts_with("refs/stash@") {
            for saved in parents.iter().skip(1) {
                local.entry(saved.clone()).or_insert(Local {
                    made: Made::Written,
                    parents: parents.iter().take(1).cloned().collect(),
                });
            }
        }
        let entry = local
            .entry(oid.to_owned())
            .or_insert(Local { made, parents });
        if made == Made::Written {
            entry.made = made;
        }
    }
    Some(local)
}

struct Change {
    commit: String,
    committed_at: u64,
    path: String,
    old: Vec<String>,
    new: String,
}

fn parse_changes(raw: &str) -> Vec<Change> {
    let mut changes = Vec::new();
    let mut commit = String::new();
    let mut committed_at = 0;
    let mut tokens = raw.split('\0').map(|t| t.trim_start_matches('\n'));
    while let Some(token) = tokens.next() {
        if let Some(header) = token.strip_prefix('\x01') {
            let (oid, time) = header.split_once(' ').unwrap_or((header, ""));
            oid.clone_into(&mut commit);
            committed_at = time.parse().unwrap_or(0);
        } else if token.starts_with(':') {
            let parents = token.chars().take_while(|c| *c == ':').count();
            let mut oids: Vec<String> = token
                .split(' ')
                .skip(parents + 1)
                .take(parents + 1)
                .map(str::to_owned)
                .collect();
            if let (Some(path), Some(new)) = (tokens.next(), oids.pop()) {
                changes.push(Change {
                    commit: commit.clone(),
                    committed_at,
                    path: path.to_owned(),
                    old: oids,
                    new,
                });
            }
        }
    }
    changes
}

pub struct History {
    top: PathBuf,
    deadline: Instant,
    blobs: Blobs,
    local: HashMap<String, Local>,
    written: HashMap<String, HashSet<String>>,
    bases: Vec<BTreeMap<String, String>>,
}

impl History {
    pub fn open(
        cfg: &Config,
        root: &Path,
        top: &Path,
        since: u64,
        deadline: Instant,
    ) -> Option<History> {
        let mut history = History {
            top: top.to_path_buf(),
            deadline,
            blobs: Blobs::open(top)?,
            local: local_commits(top, since, deadline)?,
            written: HashMap::new(),
            bases: Vec::new(),
        };
        history.bases = history
            .commits_checked_out()
            .iter()
            .map(|commit| history.tree(commit))
            .collect::<Option<_>>()?;
        let written: Vec<&str> = history
            .local
            .iter()
            .filter(|(_, l)| l.made == Made::Written)
            .map(|(oid, _)| oid.as_str())
            .collect();
        for change in history.changes(&written)? {
            let added = history.added(cfg, root, &change);
            history
                .written
                .entry(change.path)
                .or_default()
                .extend(added.into_keys());
        }
        Some(history)
    }

    fn git(&self, args: &[&str], input: String) -> Option<String> {
        output(&self.top, args, input, self.deadline)
    }

    fn commits_checked_out(&self) -> Vec<String> {
        let mut pending: Vec<String> = ["HEAD^{commit}", "MERGE_HEAD^{commit}"]
            .iter()
            .filter_map(|rev| {
                self.git(&["rev-parse", "--verify", "--quiet", rev], String::new())
                    .map(|oid| oid.trim_end().to_owned())
            })
            .collect();
        let mut seen = HashSet::new();
        let mut from_elsewhere = Vec::new();
        while let Some(oid) = pending.pop() {
            if oid.is_empty() || !seen.insert(oid.clone()) {
                continue;
            }
            match self.local.get(&oid) {
                Some(l) => pending.extend(l.parents.iter().cloned()),
                None => from_elsewhere.push(oid),
            }
        }
        from_elsewhere
    }

    fn tree(&self, commit: &str) -> Option<BTreeMap<String, String>> {
        let listing = self.git(
            &["ls-tree", "-r", "-z", "--full-tree", commit],
            String::new(),
        )?;
        Some(
            listing
                .split('\0')
                .filter_map(|entry| {
                    let (meta, path) = entry.split_once('\t')?;
                    let oid = meta.rsplit_once(' ')?.1;
                    Some((path.to_owned(), oid.to_owned()))
                })
                .collect(),
        )
    }

    fn changes(&self, commits: &[&str]) -> Option<Vec<Change>> {
        if commits.is_empty() {
            return Some(vec![]);
        }
        let mut input = commits.join("\n");
        input.push('\n');
        self.git(
            &[
                "diff-tree",
                "--stdin",
                "--root",
                "-r",
                "-c",
                "--raw",
                "-z",
                "--no-abbrev",
                "--no-renames",
                "--format=%x01%H %ct",
            ],
            input,
        )
        .as_deref()
        .map(parse_changes)
    }

    fn comments(&mut self, cfg: &Config, root: &Path, path: &str, oid: &str) -> Counts {
        let key = config::key(root, &self.top.join(path));
        if oid.bytes().all(|b| b == b'0')
            || Instant::now() > self.deadline
            || !crate::snapshot::may_hold_code(cfg, &key)
        {
            return Counts::new();
        }
        let content = self.blobs.read(oid).unwrap_or_default();
        count(&analyze::violations(
            cfg,
            &key,
            &String::from_utf8_lossy(&content),
        ))
    }

    fn added(&mut self, cfg: &Config, root: &Path, change: &Change) -> Counts {
        let mut added = self.comments(cfg, root, &change.path, &change.new);
        for oid in &change.old {
            for (fingerprint, n) in self.comments(cfg, root, &change.path, oid) {
                if let Some(left) = added.get_mut(&fingerprint) {
                    *left = left.saturating_sub(n);
                }
            }
        }
        added.retain(|_, n| *n > 0);
        added
    }

    fn relative(&self, file: &Path) -> Option<String> {
        file.strip_prefix(&self.top).ok().map(analyze::path_key)
    }

    pub fn checked_out(&mut self, cfg: &Config, root: &Path, file: &Path) -> Counts {
        let Some(path) = self.relative(file) else {
            return Counts::new();
        };
        let versions: HashSet<String> = self
            .bases
            .iter()
            .filter_map(|tree| tree.get(&path).cloned())
            .collect();
        let mut counts = Counts::new();
        for oid in versions {
            raise(&mut counts, self.comments(cfg, root, &path, &oid));
        }
        if let Some(written) = self.written.get(&path) {
            counts.retain(|fingerprint, _| !written.contains(fingerprint));
        }
        counts
    }

    pub fn files_checked_out(&self, root: &Path) -> HashSet<PathBuf> {
        self.bases
            .iter()
            .flat_map(BTreeMap::keys)
            .map(|path| self.top.join(path))
            .filter(|file| file.starts_with(root))
            .collect()
    }

    pub fn ever_committed(
        &mut self,
        cfg: &Config,
        root: &Path,
        files: &[&Path],
    ) -> Option<HashMap<PathBuf, Counts>> {
        let paths: HashSet<String> = files.iter().filter_map(|f| self.relative(f)).collect();
        let mut input = String::from("--\n");
        for path in &paths {
            input.push_str(path);
            input.push('\n');
        }
        let commits = self.git(
            &[
                "rev-list",
                "--ignore-missing",
                "--full-history",
                "--all",
                "--reflog",
                "HEAD",
                "FETCH_HEAD",
                "MERGE_HEAD",
                "CHERRY_PICK_HEAD",
                "--stdin",
            ],
            input,
        )?;
        let mut changes = self.changes(&commits.lines().collect::<Vec<_>>())?;
        changes.retain(|c| paths.contains(&c.path));
        changes.sort_by_key(|c| (c.committed_at, !self.local.contains_key(&c.commit)));
        let mut written: HashSet<(String, String)> = HashSet::new();
        let mut known: HashMap<PathBuf, Counts> = HashMap::new();
        for change in changes {
            let made = self.local.get(&change.commit).map(|l| l.made);
            if made == Some(Made::Replayed) {
                continue;
            }
            for (fingerprint, n) in self.added(cfg, root, &change) {
                let id = (change.path.clone(), fingerprint);
                if made == Some(Made::Written) {
                    written.insert(id);
                } else if !written.contains(&id) {
                    *known
                        .entry(self.top.join(&change.path))
                        .or_default()
                        .entry(id.1)
                        .or_default() += n;
                }
            }
        }
        (Instant::now() <= self.deadline).then_some(known)
    }
}
