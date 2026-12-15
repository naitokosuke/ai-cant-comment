use std::path::Path;

pub const AGENT_PROGRAMS: &[&str] = &[
    "claude",
    "codex",
    "gemini",
    "cursor-agent",
    "aider",
    "opencode",
    "goose",
    "amp",
    "crush",
    "qwen",
];

const AGENT_PACKAGES: &[&str] = &[
    "@anthropic-ai/claude-code",
    "claude-code/cli.js",
    "claude-code/cli.mjs",
    "@openai/codex",
    "@google/gemini-cli",
];

const LAUNCH_MARKERS: &[&str] = &[
    "CLAUDE_CODE_CHILD_SESSION",
    "CODEX_SANDBOX",
    "GEMINI_CLI",
    "CURSOR_AGENT",
];

const WRAPPERS: &[&str] = &[
    "sh",
    "bash",
    "zsh",
    "dash",
    "fish",
    "ksh",
    "mksh",
    "env",
    "timeout",
    "nice",
    "nohup",
    "stdbuf",
    "sandbox-exec",
];

const MAX_DEPTH: usize = 64;

#[derive(Debug, PartialEq)]
pub struct Proc {
    pub ppid: u32,
    pub comm: String,
    pub args: Vec<String>,
}

fn program_name(s: &str) -> &str {
    let base = s.rsplit('/').next().unwrap_or(s);
    let base = base.trim_start_matches('-');
    let base = base.strip_prefix('.').unwrap_or(base);
    base.strip_suffix("-wrapped").unwrap_or(base)
}

pub fn agent_name(p: &Proc) -> Option<&'static str> {
    if p.args.iter().any(|a| a == "remote-control") {
        return None;
    }
    let names = std::iter::once(p.comm.as_str()).chain(p.args.iter().take(2).map(String::as_str));
    for n in names {
        let n = program_name(n);
        if let Some(found) = AGENT_PROGRAMS.iter().find(|a| **a == n) {
            return Some(found);
        }
    }
    if p.args
        .iter()
        .any(|a| AGENT_PACKAGES.iter().any(|pkg| a.contains(pkg)))
    {
        return Some("an AI coding agent");
    }
    None
}

fn read_proc(pid: u32) -> Option<Proc> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let open = stat.find('(')?;
    let close = stat.rfind(')')?;
    let comm = stat.get(open + 1..close)?.to_owned();
    let parent = stat
        .get(close + 1..)?
        .split_whitespace()
        .nth(1)?
        .parse()
        .ok()?;
    let args = std::fs::read(format!("/proc/{pid}/cmdline"))
        .map(|b| split_nul(&b))
        .unwrap_or_default();
    Some(Proc {
        ppid: parent,
        comm,
        args,
    })
}

fn split_nul(b: &[u8]) -> Vec<String> {
    b.split(|c| *c == 0)
        .filter(|s| !s.is_empty())
        .map(|s| String::from_utf8_lossy(s).into_owned())
        .collect()
}

#[cfg(any(target_os = "macos", test))]
const KINFO_SIZE: usize = 648;
#[cfg(any(target_os = "macos", test))]
const KINFO_COMM: usize = 243;
#[cfg(any(target_os = "macos", test))]
const KINFO_COMM_LEN: usize = 17;
#[cfg(any(target_os = "macos", test))]
const KINFO_PPID: usize = 560;

#[cfg(any(target_os = "macos", test))]
fn parse_kinfo(b: &[u8]) -> Option<(u32, String)> {
    if b.len() != KINFO_SIZE {
        return None;
    }
    let ppid = i32::from_ne_bytes(b.get(KINFO_PPID..KINFO_PPID + 4)?.try_into().ok()?);
    let comm = b.get(KINFO_COMM..KINFO_COMM + KINFO_COMM_LEN)?;
    let end = comm.iter().position(|c| *c == 0).unwrap_or(comm.len());
    Some((
        u32::try_from(ppid).ok()?,
        String::from_utf8_lossy(comm.get(..end)?).into_owned(),
    ))
}

#[cfg(any(target_os = "macos", test))]
fn parse_procargs(b: &[u8]) -> Option<(Vec<String>, Option<Vec<String>>)> {
    let count = usize::try_from(i32::from_ne_bytes(b.get(..4)?.try_into().ok()?)).ok()?;
    let rest = b.get(4..)?;
    let exec_end = rest.iter().position(|c| *c == 0)?;
    let after = rest.get(exec_end..)?;
    let mut at = after.iter().position(|c| *c != 0).unwrap_or(after.len());
    let text = |s: &[u8]| String::from_utf8_lossy(s).into_owned();
    let mut args = Vec::new();
    while args.len() < count && at < after.len() {
        let field = after.get(at..)?;
        let len = field.iter().position(|c| *c == 0).unwrap_or(field.len());
        args.push(text(field.get(..len)?));
        at += len + 1;
    }
    let env = after.get(at..).filter(|e| !e.is_empty()).map(|e| {
        e.split(|c| *c == 0)
            .take_while(|s| !s.is_empty())
            .map(text)
            .collect()
    });
    Some((args, env))
}

#[cfg(target_os = "macos")]
fn read_sysctl(pid: u32) -> Option<Proc> {
    let (parent, comm) = parse_kinfo(&crate::sysctl::kinfo(pid, KINFO_SIZE)?)?;
    let (args, _) = parse_procargs(&crate::sysctl::procargs(pid)?)?;
    Some(Proc {
        ppid: parent,
        comm,
        args,
    })
}

fn has_proc() -> bool {
    Path::new("/proc/self/stat").exists()
}

pub fn read(pid: u32) -> Option<Proc> {
    if has_proc() {
        return read_proc(pid);
    }
    #[cfg(target_os = "macos")]
    {
        read_sysctl(pid)
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

fn launch_env(pid: u32) -> Option<Vec<String>> {
    if has_proc() {
        return std::fs::read(format!("/proc/{pid}/environ"))
            .ok()
            .map(|b| split_nul(&b));
    }
    #[cfg(target_os = "macos")]
    {
        crate::sysctl::procargs(pid)
            .and_then(|b| parse_procargs(&b))
            .and_then(|(_, env)| env)
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

fn launch_marker(env: &[String]) -> Option<&'static str> {
    LAUNCH_MARKERS.iter().copied().find(|m| {
        env.iter()
            .any(|e| e.split_once('=').is_some_and(|(k, _)| k == *m))
    })
}

fn parent_id() -> u32 {
    #[cfg(unix)]
    {
        std::os::unix::process::parent_id()
    }
    #[cfg(not(unix))]
    {
        0
    }
}

pub fn launched_by_agent() -> Option<String> {
    check(parent_id(), read, launch_env)
}

fn check(
    parent: u32,
    read: impl Fn(u32) -> Option<Proc>,
    launch_env: impl Fn(u32) -> Option<Vec<String>>,
) -> Option<String> {
    let unreadable = |pid: u32| {
        Some(format!(
            "ai-cant-comment could not read process {pid}, so it cannot tell who started this Claude Code session"
        ))
    };
    let mut pid = parent;
    let mut depth = 0;
    let host = loop {
        if pid == 0 || depth > MAX_DEPTH {
            return unreadable(pid);
        }
        let Some(p) = read(pid) else {
            return unreadable(pid);
        };
        if pid != 1 && WRAPPERS.contains(&program_name(&p.comm)) && agent_name(&p).is_none() {
            pid = p.ppid;
            depth += 1;
            continue;
        }
        break p;
    };
    let Some(env) = launch_env(pid) else {
        return Some(format!(
            "ai-cant-comment could not read the environment of process {pid}, so it cannot tell whether an AI agent started this Claude Code session"
        ));
    };
    if let Some(m) = launch_marker(&env) {
        return Some(format!(
            "this Claude Code session was started from a command that an AI agent ran ({m} was set when it started)"
        ));
    }
    let mut pid = host.ppid;
    while pid > 1 && depth <= MAX_DEPTH {
        let Some(p) = read(pid) else { break };
        if let Some(name) = agent_name(&p) {
            return Some(format!(
                "this Claude Code session was started by another AI agent ({name}, process {pid})"
            ));
        }
        pid = p.ppid;
        depth += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(comm: &str, args: &[&str]) -> Proc {
        Proc {
            ppid: 1,
            comm: comm.to_owned(),
            args: args.iter().map(|s| (*s).to_owned()).collect(),
        }
    }

    #[test]
    fn recognizes_agent_processes() {
        assert_eq!(
            agent_name(&p("claude", &["claude", "-p", "hi"])),
            Some("claude")
        );
        assert_eq!(
            agent_name(&p("2.1.346", &["/Users/me/.local/bin/claude"])),
            Some("claude")
        );
        assert_eq!(agent_name(&p(".claude-wrapped", &[])), Some("claude"));
        assert_eq!(
            agent_name(&p(
                "node",
                &[
                    "node",
                    "/usr/lib/node_modules/@anthropic-ai/claude-code/cli.js"
                ]
            )),
            Some("an AI coding agent")
        );
        assert_eq!(
            agent_name(&p("sh", &["/bin/sh", "/tmp/x/codex"])),
            Some("codex")
        );
        assert_eq!(agent_name(&p("zsh", &["-zsh"])), None);
        assert_eq!(
            agent_name(&p("tmux: server", &["tmux", "new", "-s", "claude"])),
            None
        );
        assert_eq!(
            agent_name(&p(
                "Claude",
                &["/Applications/Claude.app/Contents/MacOS/Claude"]
            )),
            None
        );
        assert_eq!(
            agent_name(&p("claude", &["claude", "remote-control"])),
            None
        );
    }

    #[test]
    fn launch_markers_are_matched_by_name() {
        let env = |v: &[&str]| v.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert_eq!(
            launch_marker(&env(&["PATH=/bin", "CLAUDE_CODE_CHILD_SESSION=1"])),
            Some("CLAUDE_CODE_CHILD_SESSION")
        );
        assert_eq!(
            launch_marker(&env(&["CLAUDECODE=1", "X=CLAUDE_CODE_CHILD_SESSION=1"])),
            None
        );
    }

    type Row = (u32, u32, &'static str, &'static [&'static str]);

    fn tree(procs: &[Row]) -> impl Fn(u32) -> Option<Proc> + '_ {
        move |pid| {
            procs.iter().find(|t| t.0 == pid).map(|t| Proc {
                ppid: t.1,
                comm: t.2.to_owned(),
                args: t.3.iter().map(|s| (*s).to_owned()).collect(),
            })
        }
    }

    fn no_env() -> impl Fn(u32) -> Option<Vec<String>> {
        |_| Some(Vec::new())
    }

    #[test]
    fn a_shell_script_named_after_an_agent_is_not_skipped_as_a_wrapper() {
        let procs: &[Row] = &[
            (40, 30, "sh", &["sh", "-c", "ai-cant-comment hook claude"]),
            (30, 20, "/bin/sh", &["/bin/sh", "/tmp/inner/claude", "sh"]),
            (
                20,
                10,
                "/bin/sh",
                &["/bin/sh", "/tmp/outer/claude", "/tmp/inner/claude"],
            ),
            (10, 1, "zsh", &["-zsh"]),
        ];
        let why = check(40, tree(procs), no_env()).unwrap_or_default();
        assert!(why.contains("process 20"), "{why}");
        let alone = &procs[..2];
        let host_only: Vec<_> = alone
            .iter()
            .copied()
            .chain(std::iter::once((20, 1, "zsh", &["-zsh"][..])))
            .collect();
        assert_eq!(check(40, tree(&host_only), no_env()), None);
    }

    #[test]
    fn a_grant_is_refused_when_the_parent_cannot_be_read() {
        let why = check(40, |_| None, no_env()).unwrap_or_default();
        assert!(why.contains("could not read process 40"), "{why}");
        let procs: &[Row] = &[(40, 30, "sh", &["sh"])];
        let why = check(40, tree(procs), no_env()).unwrap_or_default();
        assert!(why.contains("could not read process 30"), "{why}");
    }

    #[test]
    fn a_grant_is_refused_when_the_launch_environment_cannot_be_read() {
        let procs: &[Row] = &[
            (40, 30, "sh", &["sh", "-c", "ai-cant-comment hook claude"]),
            (30, 1, "claude", &["claude"]),
        ];
        let why = check(40, tree(procs), |_| None).unwrap_or_default();
        assert!(
            why.contains("could not read the environment of process 30"),
            "{why}"
        );
        let marked = |_| Some(vec!["CLAUDE_CODE_CHILD_SESSION=1".to_owned()]);
        let why = check(40, tree(procs), marked).unwrap_or_default();
        assert!(why.contains("CLAUDE_CODE_CHILD_SESSION"), "{why}");
        assert_eq!(check(40, tree(procs), no_env()), None);
    }

    fn kinfo(ppid: i32, comm: &[u8]) -> Vec<u8> {
        let mut b = vec![0xaa; KINFO_SIZE];
        b[KINFO_PPID..KINFO_PPID + 4].copy_from_slice(&ppid.to_ne_bytes());
        b[KINFO_COMM..KINFO_COMM + KINFO_COMM_LEN].fill(0);
        b[KINFO_COMM..KINFO_COMM + comm.len()].copy_from_slice(comm);
        b
    }

    #[test]
    fn kinfo_proc_gives_the_parent_and_the_command_name() {
        assert_eq!(
            parse_kinfo(&kinfo(4321, b"claude")),
            Some((4321, "claude".to_owned()))
        );
        assert_eq!(
            parse_kinfo(&kinfo(7, b"0123456789abcdefg")),
            Some((7, "0123456789abcdefg".to_owned()))
        );
        assert_eq!(parse_kinfo(&kinfo(-1, b"sh")), None);
        assert_eq!(parse_kinfo(&[0; 16]), None);
    }

    #[test]
    fn procargs_gives_the_arguments_and_the_environment() {
        let mut b = 3_i32.to_ne_bytes().to_vec();
        b.extend_from_slice(b"/bin/sh\0\0\0\0/bin/sh\0/tmp/x/claude\0\0HOME=/h\0CLAUDE_CODE_CHILD_SESSION=1\0\0junk\0");
        let (args, env) = parse_procargs(&b).unwrap_or_default();
        assert_eq!(args, ["/bin/sh", "/tmp/x/claude", ""]);
        assert_eq!(
            env.unwrap_or_default(),
            ["HOME=/h", "CLAUDE_CODE_CHILD_SESSION=1"]
        );
        assert_eq!(parse_procargs(&[1, 0]), None);
    }

    #[test]
    fn procargs_without_an_environment_is_not_an_empty_environment() {
        let mut omitted = 2_i32.to_ne_bytes().to_vec();
        omitted.extend_from_slice(b"/bin/sh\0\0\0/bin/sh\0/tmp/x/claude\0");
        let (args, env) = parse_procargs(&omitted).unwrap_or_default();
        assert_eq!(args, ["/bin/sh", "/tmp/x/claude"]);
        assert_eq!(env, None);
        let mut empty = omitted.clone();
        empty.extend_from_slice(b"\0executable_path=/bin/sh\0\0");
        let (_, env) = parse_procargs(&empty).unwrap_or_default();
        assert_eq!(env, Some(Vec::new()));
    }

    #[test]
    fn this_process_and_its_parent_can_be_read() {
        if cfg!(not(any(target_os = "linux", target_os = "macos"))) {
            return;
        }
        let me = read(std::process::id());
        assert_eq!(me.as_ref().map(|p| p.ppid), Some(parent_id()));
        assert!(me.is_some_and(|p| !p.args.is_empty()));
        assert!(read(parent_id()).is_some());
        assert!(launch_env(std::process::id())
            .unwrap_or_default()
            .iter()
            .any(|e| e.starts_with("PATH=")));
    }
}
