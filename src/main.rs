mod analyze;
mod ancestry;
mod cli;
mod config;
mod extract;
mod guard;
mod history;
mod hook;
mod ignored;
mod lang;
mod lex;
mod protect;
mod report;
mod scan;
mod setup;
mod shell;
mod snapshot;
mod state;
#[cfg(target_os = "macos")]
mod sysctl;

use anyhow::Result;
use cli::{ClaudeEvent, Cli, Cmd, Format};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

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
    let dir = cli_root.map_or_else(
        || std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
        Path::to_path_buf,
    );
    std::fs::canonicalize(&dir).unwrap_or(dir)
}

fn check(root: &Path, paths: Vec<PathBuf>, format: Format, verbose: bool) -> Result<u8> {
    let cfg = config::Config::load()?;
    let paths = if paths.is_empty() {
        vec![root.to_path_buf()]
    } else {
        paths
    };
    let res = scan::scan_paths(&cfg, root, &paths);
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
    if format == Format::Text {
        eprintln!(
            "ai-cant-comment: {} comment(s) not allowed.",
            violations.len()
        );
    }
    Ok(1)
}

fn run(cli: Cli) -> Result<u8> {
    match cli.cmd {
        Cmd::Check {
            paths,
            format,
            verbose,
        } => check(&root(cli.root.as_deref()), paths, format, verbose),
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
                Ok(hook::Outcome::Notice(msg)) => {
                    println!("{}", serde_json::json!({ "systemMessage": msg }));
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
        Cmd::Init(args) => setup::init(&args),
        Cmd::Dotfiles(args) => setup::dotfiles(&args),
        Cmd::Print { what, command } => setup::print(what, &command),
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
