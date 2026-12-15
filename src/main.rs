mod analyze;
mod ancestry;
mod cli;
mod config;
mod extract;
mod fix;
mod git;
mod guard;
mod hook;
mod human;
mod lang;
mod ledger;
mod lex;
mod protect;
mod report;
mod scan;
mod setup;
mod state;
#[cfg(target_os = "macos")]
mod sysctl;

use anyhow::{bail, Result};
use cli::{ClaudeEvent, Cli, Cmd, Format, Target};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

impl Target {
    fn mode(&self) -> Result<git::Mode> {
        let n = u8::from(self.staged) + u8::from(self.worktree) + u8::from(self.base.is_some());
        if n > 1 {
            bail!("use only one of --staged, --worktree, --base");
        }
        Ok(if self.staged {
            git::Mode::Staged
        } else if let Some(b) = &self.base {
            git::Mode::Base(b.clone())
        } else {
            git::Mode::Worktree
        })
    }
}

fn main() -> ExitCode {
    let args = std::env::args_os()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let cli = match cli::parse(args) {
        cli::Parsed::Run(c) => c,
        cli::Parsed::Exit(code, text) => {
            if code == 0 {
                print!("{text}");
            } else {
                eprint!("{text}");
            }
            return ExitCode::from(code);
        }
    };
    match run(cli) {
        Ok(code) => ExitCode::from(code),
        Err(e) => {
            eprintln!("ai-cant-comment: error: {e:#}");
            ExitCode::from(2)
        }
    }
}

fn root(cli_root: Option<&Path>) -> PathBuf {
    match cli_root {
        Some(r) => std::fs::canonicalize(r).unwrap_or_else(|_| r.to_path_buf()),
        None => scan::root_for(&std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))),
    }
}

fn check(
    root: &Path,
    target: &Target,
    all: bool,
    paths: Vec<PathBuf>,
    format: Format,
    verbose: bool,
    interactive: bool,
) -> Result<u8> {
    let root = root.to_path_buf();
    let cfg = config::Config::load(&root)?;
    let mut ledger = ledger::Ledger::load(&cfg.ledger_path())?;
    let res = if all || !paths.is_empty() {
        let paths = if paths.is_empty() {
            vec![root.clone()]
        } else {
            paths
        };
        scan::scan_paths(&cfg, &paths, &ledger)
    } else {
        scan::scan_git(&cfg, target.mode()?, &ledger)?
    };
    let violations = res.violations();
    match format {
        Format::Json => println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "files_checked": res.files_checked,
                "violations": violations.len(),
                "findings": res.findings,
            }))?
        ),
        Format::Github => print!("{}", report::github(&res.findings)),
        Format::Text => print!("{}", report::text(&res.findings, verbose)),
    }
    if violations.is_empty() {
        if format == Format::Text && verbose {
            eprintln!(
                "ai-cant-comment: ok ({} file(s) checked)",
                res.files_checked
            );
        }
        return Ok(0);
    }
    if interactive && human::agent_env().is_none() && human::tty_available() {
        let summary = format!(
            "\nai-cant-comment: {} new comment(s) above are not approved.",
            violations.len()
        );
        if human::confirm_on_tty(&summary)? {
            for f in &violations {
                ledger.add(&f.path, &f.fingerprint, &f.comment.text);
            }
            ledger.save()?;
            if matches!(target.mode()?, git::Mode::Staged) {
                let lp = cfg.ledger_path();
                drop(git::git(&root, &["add", "--", &lp.to_string_lossy()]));
            }
            eprintln!(
                "ai-cant-comment: approved {} comment(s); recorded in {}",
                violations.len(),
                cfg.raw.ledger
            );
            return Ok(0);
        }
        eprintln!("ai-cant-comment: not approved.");
    }
    if format == Format::Text {
        eprintln!(
            "ai-cant-comment: {} new comment(s) not allowed. Remove them (`ai-cant-comment fix`), or approve them yourself (`ai-cant-comment approve{}`).",
            violations.len(),
            if matches!(target.mode()?, git::Mode::Staged) { " --staged" } else { "" }
        );
    }
    Ok(1)
}

fn fix(root: &Path, dry_run: bool) -> Result<u8> {
    let root = root.to_path_buf();
    let cfg = config::Config::load(&root)?;
    let ledger = ledger::Ledger::load(&cfg.ledger_path())?;
    let res = scan::scan_git(&cfg, git::Mode::Worktree, &ledger)?;
    let violations = res.violations();
    if violations.is_empty() {
        println!("ai-cant-comment: nothing to remove");
        return Ok(0);
    }
    let mut by_file: std::collections::BTreeMap<PathBuf, Vec<&analyze::Finding>> =
        std::collections::BTreeMap::new();
    for f in &violations {
        by_file.entry(f.path.clone()).or_default().push(f);
    }
    for (rel, fs) in by_file {
        let abs = cfg.root.join(&rel);
        let src = std::fs::read_to_string(&abs)?;
        let Some(l) = analyze::detect_lang(&cfg, &rel, &src) else {
            continue;
        };
        let out = fix::remove_comments(l, &src, &fs);
        println!("{}: removing {} comment(s)", rel.display(), fs.len());
        if !dry_run {
            std::fs::write(&abs, out)?;
        }
    }
    Ok(0)
}

fn approve(root: &Path, target: &Target) -> Result<u8> {
    let root = root.to_path_buf();
    let cfg = config::Config::load(&root)?;
    let mut ledger = ledger::Ledger::load(&cfg.ledger_path())?;
    if let Some(v) = human::agent_env() {
        bail!("refusing to approve comments: running inside an AI agent ({v} is set). Run this yourself in a terminal.");
    }
    let mode = target.mode()?;
    let res = scan::scan_git(&cfg, mode.clone(), &ledger)?;
    let violations = res.violations();
    if violations.is_empty() {
        println!("ai-cant-comment: nothing to approve");
        return Ok(0);
    }
    let listing = report::text(&res.findings, false);
    let summary = format!(
        "{listing}\nai-cant-comment: {} comment(s) will be recorded as human-approved in {}.",
        violations.len(),
        cfg.raw.ledger
    );
    if !human::confirm_on_tty(&summary)? {
        eprintln!("ai-cant-comment: cancelled");
        return Ok(1);
    }
    for f in &violations {
        ledger.add(&f.path, &f.fingerprint, &f.comment.text);
    }
    ledger.save()?;
    if matches!(mode, git::Mode::Staged) {
        let lp = cfg.ledger_path();
        drop(git::git(&root, &["add", "--", &lp.to_string_lossy()]));
    }
    println!("ai-cant-comment: approved {} comment(s)", violations.len());
    Ok(0)
}

fn run(cli: Cli) -> Result<u8> {
    match cli.cmd {
        Cmd::Check {
            target,
            all,
            paths,
            format,
            verbose,
            interactive,
        } => check(
            &root(cli.root.as_deref()),
            &target,
            all,
            paths,
            format,
            verbose,
            interactive,
        ),
        Cmd::Fix { dry_run } => fix(&root(cli.root.as_deref()), dry_run),
        Cmd::Approve { target } => approve(&root(cli.root.as_deref()), &target),
        Cmd::Hook { event } => {
            let input = match hook::read_stdin_json() {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("ai-cant-comment: could not read hook input: {e}");
                    return Ok(if matches!(event, ClaudeEvent::PreToolUse) {
                        2
                    } else {
                        0
                    });
                }
            };
            let result = match event {
                ClaudeEvent::PreToolUse => hook::pre_tool_use(&input),
                ClaudeEvent::UserPromptSubmit => hook::user_prompt_submit(&input),
                ClaudeEvent::Stop => hook::stop(&input),
                ClaudeEvent::ConfigChange => Ok(hook::config_change(&input)),
                ClaudeEvent::SessionStart => hook::session_start(&input),
            };
            match result {
                Ok(hook::Outcome::Allow(msg)) => {
                    if let Some(m) = msg {
                        println!("{m}");
                    }
                    Ok(0)
                }
                Ok(hook::Outcome::Block(msg)) => {
                    eprintln!("{msg}");
                    Ok(2)
                }
                Err(e) => {
                    if matches!(event, ClaudeEvent::PreToolUse) {
                        eprintln!("ai-cant-comment hook error (blocking to stay safe; ask the user to fix the setup): {e:#}");
                        Ok(2)
                    } else {
                        eprintln!("ai-cant-comment hook error: {e:#}");
                        Ok(0)
                    }
                }
            }
        }
        Cmd::Init(args) => setup::init(&root(cli.root.as_deref()), args),
        Cmd::Dotfiles(args) => setup::dotfiles(&args),
        Cmd::Print {
            what,
            command,
            if_missing,
        } => setup::print(what, &command, if_missing),
        Cmd::Doctor => Ok(setup::doctor(&root(cli.root.as_deref()))),
        Cmd::Langs => {
            for l in lang::ALL {
                println!(
                    "{:<11} {}",
                    l.name(),
                    l.extensions()
                        .iter()
                        .map(|e| format!(".{e}"))
                        .collect::<Vec<_>>()
                        .join(" ")
                );
            }
            Ok(0)
        }
    }
}
