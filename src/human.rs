use anyhow::{bail, Result};
use std::fs::OpenOptions;
use std::io::{BufRead, BufReader, Write};

pub const AGENT_ENV_VARS: &[&str] = &[
    "CLAUDECODE",
    "CLAUDE_CODE_CHILD_SESSION",
    "CLAUDE_CODE_ENTRYPOINT",
    "CURSOR_AGENT",
    "CODEX_SANDBOX",
    "CODEX_SANDBOX_NETWORK_DISABLED",
    "GEMINI_CLI",
    "AIDER_MODEL",
];

pub fn agent_env() -> Option<&'static str> {
    AGENT_ENV_VARS
        .iter()
        .copied()
        .find(|v| std::env::var_os(v).is_some())
}

fn random_code() -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let mut bytes = [0u8; 4];
    let from_urandom = std::fs::File::open("/dev/urandom")
        .and_then(|mut f| std::io::Read::read_exact(&mut f, &mut bytes))
        .is_ok();
    if !from_urandom {
        let n = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(7, |d| d.subsec_nanos());
        bytes = n.to_le_bytes();
    }
    bytes
        .iter()
        .map(|b| ALPHABET[(*b as usize) % ALPHABET.len()] as char)
        .collect()
}

pub fn tty_available() -> bool {
    OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/tty")
        .is_ok()
}

pub fn confirm_on_tty(summary: &str) -> Result<bool> {
    if let Some(v) = agent_env() {
        bail!("refusing to approve comments: running inside an AI agent (environment variable {v} is set). Run this yourself in a terminal.");
    }
    let tty = OpenOptions::new().read(true).write(true).open("/dev/tty");
    let Ok(tty) = tty else {
        bail!("refusing to approve comments: no interactive terminal (/dev/tty). Approval must be typed by a human.");
    };
    let code = random_code();
    let mut w = tty.try_clone()?;
    write!(w, "{summary}\nTo approve these comments, type {code} and press Enter (anything else cancels): ")?;
    w.flush()?;
    let mut line = String::new();
    BufReader::new(tty).read_line(&mut line)?;
    Ok(line.trim().eq_ignore_ascii_case(&code))
}
