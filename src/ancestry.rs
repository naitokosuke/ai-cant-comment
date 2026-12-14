use std::path::Path;
use std::process::{Command, Stdio};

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

fn ps(args: &[&str]) -> Option<String> {
    let out = Command::new("ps")
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

fn read_ps(pid: u32) -> Option<Proc> {
    let id = pid.to_string();
    let head = ps(&["-o", "ppid=", "-o", "comm=", "-p", &id])?;
    let (parent, comm) = head.trim().split_once(char::is_whitespace)?;
    let args = ps(&["-ww", "-o", "args=", "-p", &id])
        .map(|a| a.split_whitespace().map(String::from).collect())
        .unwrap_or_default();
    Some(Proc {
        ppid: parent.trim().parse().ok()?,
        comm: comm.trim().to_owned(),
        args,
    })
}

fn has_proc() -> bool {
    Path::new("/proc/self/stat").exists()
}

pub fn read(pid: u32) -> Option<Proc> {
    if has_proc() {
        read_proc(pid)
    } else {
        read_ps(pid)
    }
}

fn launch_env(pid: u32) -> Vec<String> {
    if has_proc() {
        return std::fs::read(format!("/proc/{pid}/environ"))
            .map(|b| split_nul(&b))
            .unwrap_or_default();
    }
    ps(&["-E", "-ww", "-o", "command=", "-p", &pid.to_string()])
        .map(|a| a.split_whitespace().map(String::from).collect())
        .unwrap_or_default()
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
    let mut pid = parent_id();
    let mut depth = 0;
    let host = loop {
        if pid == 0 || depth > MAX_DEPTH {
            return None;
        }
        let p = read(pid)?;
        if pid != 1 && WRAPPERS.contains(&program_name(&p.comm)) {
            pid = p.ppid;
            depth += 1;
            continue;
        }
        break p;
    };
    if let Some(m) = launch_marker(&launch_env(pid)) {
        return Some(format!(
            "it was started from a command that an AI agent ran ({m} was set when it started)"
        ));
    }
    let mut pid = host.ppid;
    while pid > 1 && depth <= MAX_DEPTH {
        let Some(p) = read(pid) else { break };
        if let Some(name) = agent_name(&p) {
            return Some(format!(
                "it was started by another AI agent ({name}, process {pid})"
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

    #[test]
    fn proc_and_ps_agree_on_this_process() {
        if !has_proc() || ps(&["-o", "pid=", "-p", "1"]).is_none() {
            return;
        }
        let me = std::process::id();
        let a = read_proc(me).unwrap();
        let b = read_ps(me).unwrap();
        assert_eq!(a.ppid, b.ppid);
        assert_eq!(a.args, b.args);
    }
}
