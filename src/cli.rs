use crate::setup::{DotfilesArgs, IfMissing, InitArgs, Layout, PrintWhat};
use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::PathBuf;

pub const NAME: &str = env!("CARGO_PKG_NAME");
const VERSION: &str = env!("CARGO_PKG_VERSION");
const ABOUT: &str =
    "Forbid code comments that AI agents add on their own; allow them only when a human says so.";

pub struct Target {
    pub staged: bool,
    pub worktree: bool,
    pub base: Option<String>,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Format {
    Text,
    Json,
    Github,
}

#[derive(Clone, Copy)]
pub enum ClaudeEvent {
    PreToolUse,
    UserPromptSubmit,
    Stop,
    ConfigChange,
    SessionStart,
}

pub enum Cmd {
    Check {
        target: Target,
        all: bool,
        paths: Vec<PathBuf>,
        format: Format,
        verbose: bool,
        interactive: bool,
    },
    Fix {
        dry_run: bool,
    },
    Approve {
        target: Target,
    },
    Hook {
        event: ClaudeEvent,
    },
    Init(InitArgs),
    Dotfiles(DotfilesArgs),
    Print {
        what: PrintWhat,
        command: String,
        if_missing: IfMissing,
    },
    Doctor,
    Langs,
}

pub struct Cli {
    pub root: Option<PathBuf>,
    pub cmd: Cmd,
}

pub enum Parsed {
    Run(Cli),
    Exit(u8, String),
}

#[derive(Clone, Copy)]
struct Opt {
    long: &'static str,
    short: Option<char>,
    value: Option<&'static str>,
    help: &'static str,
}

struct Sub {
    name: &'static str,
    about: &'static str,
    opts: &'static [Opt],
    args: &'static [(&'static str, &'static str)],
    many: bool,
}

const fn flag(long: &'static str, help: &'static str) -> Opt {
    Opt {
        long,
        short: None,
        value: None,
        help,
    }
}

const fn val(long: &'static str, value: &'static str, help: &'static str) -> Opt {
    Opt {
        long,
        short: None,
        value: Some(value),
        help,
    }
}

const TARGET: [Opt; 3] = [
    flag("staged", "Check staged changes against HEAD (pre-commit)"),
    flag(
        "worktree",
        "Check working tree (incl. untracked) against HEAD [default]",
    ),
    val(
        "base",
        "REF",
        "Check commits since merge-base with REF (CI), e.g. origin/main",
    ),
];

const SUBS: &[Sub] = &[
    Sub {
        name: "check",
        about: "Report comments added by the current changes (exit 1 if any are not allowed)",
        opts: &[
            TARGET[0],
            TARGET[1],
            TARGET[2],
            flag("all", "Ignore git; report every comment in these files/dirs"),
            val("format", "text|json|github", "Output format [default: text]"),
            Opt { long: "verbose", short: Some('v'), value: None, help: "Also list comments that were allowed and why" },
            flag("interactive", "If a human is at the terminal, offer to approve the comments instead of failing (for git hooks)"),
        ],
        args: &[("PATH", "Files or directories to check")],
        many: true,
    },
    Sub {
        name: "fix",
        about: "Delete the comments that the current changes added (working tree only)",
        opts: &[flag("dry-run", "Show what would be removed without changing files")],
        args: &[],
        many: false,
    },
    Sub {
        name: "approve",
        about: "Human-only: approve the new comments in the ledger after typing a confirmation code",
        opts: &TARGET,
        args: &[],
        many: false,
    },
    Sub {
        name: "hook",
        about: "Entry points for agent hooks (reads hook JSON on stdin)",
        opts: &[],
        args: &[
            ("AGENT", "claude"),
            ("EVENT", "pre-tool-use|user-prompt-submit|stop|config-change|session-start"),
        ],
        many: false,
    },
    Sub {
        name: "init",
        about: "Set up config, Claude Code hooks, git pre-commit hook and/or a GitHub workflow",
        opts: &[
            flag("config", "Write the repository config file"),
            flag("claude", "Add hooks to .claude/settings.json"),
            flag("git-hook", "Install .git/hooks/pre-commit"),
            flag("github", "Write a GitHub workflow"),
            flag("user", "Use ~/.claude/settings.json instead of the project's"),
            flag("managed", "Install the Claude Code hooks as managed settings for every session on this machine (run with sudo); the agent cannot remove them"),
            val("command", "CMD", "Command used in hooks, e.g. an absolute path [default: the program name]"),
        ],
        args: &[],
        many: false,
    },
    Sub {
        name: "dotfiles",
        about: "Write global config, global git hooks and Claude Code user settings into a dotfiles directory (idempotent, no machine-specific paths)",
        opts: &[
            val("layout", "home|chezmoi", "home: files named as in $HOME (stow, yadm, bare repo); chezmoi: chezmoi source names [default: home]"),
            val("hooks-dir", "DIR", "Global git hooks dir, relative to $HOME [default: .config/git/hooks]"),
            val("if-missing", "block|warn", "What the git hook does when the program is not installed [default: block]"),
            flag("no-claude", "Skip the Claude Code settings file"),
            flag("no-git-hooks", "Skip the global git hooks"),
            val("command", "CMD", "Command used in hooks; keep the default so the files work on every machine"),
        ],
        args: &[("DIR", "Directory that mirrors $HOME in your dotfiles repo")],
        many: false,
    },
    Sub {
        name: "print",
        about: "Print a config file or hook to stdout (for home-manager, Nix or templates)",
        opts: &[
            val("command", "CMD", "Command used in hooks [default: the program name]"),
            val("if-missing", "block|warn", "What the git hook does when the program is not installed [default: block]"),
        ],
        args: &[("WHAT", "claude-settings|global-config|git-hook|hook-names")],
        many: false,
    },
    Sub { name: "doctor", about: "Check that every layer is wired up correctly", opts: &[], args: &[], many: false },
    Sub { name: "langs", about: "List supported languages and file extensions", opts: &[], args: &[], many: false },
];

fn top_help() -> String {
    let mut s = format!("{ABOUT}\n\nUsage: {NAME} [--root DIR] <COMMAND>\n\nCommands:\n");
    for sub in SUBS {
        _ = writeln!(s, "  {:<10} {}", sub.name, sub.about);
    }
    s.push_str("\nOptions:\n      --root <DIR>  Project root (default: nearest dir with a config file or .git)\n  -h, --help        Print help\n  -V, --version     Print version\n");
    s
}

fn sub_help(sub: &Sub) -> String {
    let mut usage = format!("Usage: {NAME} {}", sub.name);
    if !sub.opts.is_empty() {
        usage.push_str(" [OPTIONS]");
    }
    for (a, _) in sub.args {
        if sub.many {
            _ = write!(usage, " [{a}]...");
        } else {
            _ = write!(usage, " <{a}>");
        }
    }
    let mut s = format!("{}\n\n{usage}\n", sub.about);
    if !sub.args.is_empty() {
        s.push_str("\nArguments:\n");
        for (a, h) in sub.args {
            _ = writeln!(s, "  <{a}>  {h}");
        }
    }
    s.push_str("\nOptions:\n");
    for o in sub.opts {
        let short = o.short.map_or_else(|| "    ".into(), |c| format!("-{c}, "));
        let v = o.value.map(|v| format!(" <{v}>")).unwrap_or_default();
        _ = write!(s, "  {short}--{}{v}\n          {}\n", o.long, o.help);
    }
    s.push_str("      --root <DIR>\n          Project root\n  -h, --help\n          Print help\n");
    s
}

fn usage_error(msg: &str, sub: Option<&str>) -> Parsed {
    let hint = match sub {
        Some(s) => format!("{NAME} {s} --help"),
        None => format!("{NAME} --help"),
    };
    Parsed::Exit(
        2,
        format!("error: {msg}\n\nFor more information, try '{hint}'.\n"),
    )
}

fn pick<T: Copy>(name: &str, value: &str, choices: &[(&str, T)], sub: &str) -> Result<T, Parsed> {
    choices
        .iter()
        .find(|(n, _)| *n == value)
        .map(|(_, v)| *v)
        .ok_or_else(|| {
            let list = choices
                .iter()
                .map(|(n, _)| *n)
                .collect::<Vec<_>>()
                .join(", ");
            usage_error(
                &format!("invalid value '{value}' for '{name}' (possible values: {list})"),
                Some(sub),
            )
        })
}

pub fn parse(args: Vec<String>) -> Parsed {
    parse_inner(args).unwrap_or_else(|p| p)
}

struct Tokens {
    root: Option<PathBuf>,
    sub: Option<&'static Sub>,
    opts: HashMap<&'static str, String>,
    pos: Vec<String>,
}

fn tokenize(args: Vec<String>) -> Result<Tokens, Parsed> {
    let mut root: Option<PathBuf> = None;
    let mut sub: Option<&'static Sub> = None;
    let mut opts: HashMap<&'static str, String> = HashMap::new();
    let mut pos: Vec<String> = Vec::new();
    let mut it = args.into_iter().skip(1);
    let mut only_pos = false;
    while let Some(a) = it.next() {
        if only_pos || !a.starts_with('-') || a == "-" {
            match sub {
                None => {
                    sub = Some(SUBS.iter().find(|s| s.name == a).ok_or_else(|| {
                        usage_error(&format!("unrecognized subcommand '{a}'"), None)
                    })?);
                }
                Some(_) => pos.push(a),
            }
            continue;
        }
        if a == "--" {
            only_pos = true;
            continue;
        }
        if a == "-h" || a == "--help" {
            let text = sub.map_or_else(top_help, sub_help);
            return Err(Parsed::Exit(0, text));
        }
        if sub.is_none() && (a == "-V" || a == "--version") {
            return Err(Parsed::Exit(0, format!("{NAME} {VERSION}\n")));
        }
        let (key, inline) = if let Some(rest) = a.strip_prefix("--") {
            match rest.split_once('=') {
                Some((k, v)) => (k.to_owned(), Some(v.to_owned())),
                None => (rest.to_owned(), None),
            }
        } else {
            let c = a.chars().nth(1).unwrap_or('-');
            let found = sub.and_then(|s| s.opts.iter().find(|o| o.short == Some(c)));
            match found {
                Some(o) if a.len() == 2 => (o.long.to_owned(), None),
                _ => {
                    return Err(usage_error(
                        &format!("unexpected argument '{a}'"),
                        sub.map(|s| s.name),
                    ))
                }
            }
        };
        let take = |inline: Option<String>,
                    it: &mut dyn Iterator<Item = String>|
         -> Result<String, Parsed> {
            inline.or_else(|| it.next()).ok_or_else(|| {
                usage_error(
                    &format!("a value is required for '--{key}'"),
                    sub.map(|s| s.name),
                )
            })
        };
        if key == "root" {
            root = Some(PathBuf::from(take(inline, &mut it)?));
            continue;
        }
        let Some(s) = sub else {
            return Err(usage_error(&format!("unexpected argument '{a}'"), None));
        };
        let Some(o) = s.opts.iter().find(|o| o.long == key) else {
            return Err(usage_error(
                &format!("unexpected argument '--{key}'"),
                Some(s.name),
            ));
        };
        let v = match o.value {
            Some(_) => take(inline, &mut it)?,
            None if inline.is_some() => {
                return Err(usage_error(
                    &format!("'--{key}' takes no value"),
                    Some(s.name),
                ))
            }
            None => String::new(),
        };
        opts.insert(o.long, v);
    }
    Ok(Tokens {
        root,
        sub,
        opts,
        pos,
    })
}

fn parse_inner(args: Vec<String>) -> Result<Parsed, Parsed> {
    let Tokens {
        root,
        sub,
        opts,
        pos,
    } = tokenize(args)?;
    let Some(s) = sub else {
        return Ok(Parsed::Exit(2, top_help()));
    };
    let name = s.name;
    if !s.many && pos.len() > s.args.len() {
        return Err(usage_error(
            &format!("unexpected argument '{}'", pos[s.args.len()]),
            Some(name),
        ));
    }
    if !s.many && pos.len() < s.args.len() {
        return Err(usage_error(
            &format!("the argument <{}> is required", s.args[pos.len()].0),
            Some(name),
        ));
    }
    let cmd = build_cmd(s, &opts, &pos)?;
    Ok(Parsed::Run(Cli { root, cmd }))
}

fn build_cmd(s: &Sub, opts: &HashMap<&'static str, String>, pos: &[String]) -> Result<Cmd, Parsed> {
    let name = s.name;
    let has = |k: &str| opts.contains_key(k);
    let get = |k: &str| opts.get(k).cloned();
    let target = || Target {
        staged: has("staged"),
        worktree: has("worktree"),
        base: get("base"),
    };
    let command = get("command").unwrap_or_else(|| NAME.to_owned());
    Ok(match name {
        "check" => Cmd::Check {
            target: target(),
            all: has("all"),
            paths: pos.iter().map(PathBuf::from).collect(),
            format: format_opt(opts, name)?,
            verbose: has("verbose"),
            interactive: has("interactive"),
        },
        "fix" => Cmd::Fix {
            dry_run: has("dry-run"),
        },
        "approve" => Cmd::Approve { target: target() },
        "hook" => Cmd::Hook {
            event: hook_event(pos, name)?,
        },
        "init" => Cmd::Init(InitArgs {
            config: has("config"),
            claude: has("claude"),
            git_hook: has("git-hook"),
            github: has("github"),
            user: has("user"),
            managed: has("managed"),
            command,
        }),
        "dotfiles" => Cmd::Dotfiles(DotfilesArgs {
            dir: PathBuf::from(&pos[0]),
            layout: layout_opt(opts, name)?,
            hooks_dir: get("hooks-dir").unwrap_or_else(|| ".config/git/hooks".into()),
            if_missing: if_missing_opt(opts, name)?,
            no_claude: has("no-claude"),
            no_git_hooks: has("no-git-hooks"),
            command,
        }),
        "print" => Cmd::Print {
            what: print_what(pos, name)?,
            command,
            if_missing: if_missing_opt(opts, name)?,
        },
        "doctor" => Cmd::Doctor,
        _ => Cmd::Langs,
    })
}

fn format_opt(opts: &HashMap<&'static str, String>, name: &'static str) -> Result<Format, Parsed> {
    opts.get("format").map_or(Ok(Format::Text), |v| {
        pick(
            "--format",
            v,
            &[
                ("text", Format::Text),
                ("json", Format::Json),
                ("github", Format::Github),
            ],
            name,
        )
    })
}

fn layout_opt(opts: &HashMap<&'static str, String>, name: &'static str) -> Result<Layout, Parsed> {
    opts.get("layout").map_or(Ok(Layout::Home), |v| {
        pick(
            "--layout",
            v,
            &[("home", Layout::Home), ("chezmoi", Layout::Chezmoi)],
            name,
        )
    })
}

fn if_missing_opt(
    opts: &HashMap<&'static str, String>,
    name: &'static str,
) -> Result<IfMissing, Parsed> {
    opts.get("if-missing").map_or(Ok(IfMissing::Block), |v| {
        pick(
            "--if-missing",
            v,
            &[("block", IfMissing::Block), ("warn", IfMissing::Warn)],
            name,
        )
    })
}

fn hook_event(pos: &[String], name: &'static str) -> Result<ClaudeEvent, Parsed> {
    pick("<AGENT>", &pos[0], &[("claude", ())], name)?;
    pick(
        "<EVENT>",
        &pos[1],
        &[
            ("pre-tool-use", ClaudeEvent::PreToolUse),
            ("user-prompt-submit", ClaudeEvent::UserPromptSubmit),
            ("stop", ClaudeEvent::Stop),
            ("config-change", ClaudeEvent::ConfigChange),
            ("session-start", ClaudeEvent::SessionStart),
        ],
        name,
    )
}

fn print_what(pos: &[String], name: &'static str) -> Result<PrintWhat, Parsed> {
    pick(
        "<WHAT>",
        &pos[0],
        &[
            ("claude-settings", PrintWhat::ClaudeSettings),
            ("global-config", PrintWhat::GlobalConfig),
            ("git-hook", PrintWhat::GitHook),
            ("hook-names", PrintWhat::HookNames),
        ],
        name,
    )
}
