use crate::setup::{DotfilesArgs, InitArgs, Layout, PrintWhat};
use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::PathBuf;

pub const NAME: &str = env!("CARGO_PKG_NAME");
const VERSION: &str = env!("CARGO_PKG_VERSION");
const ABOUT: &str =
    "Forbid code comments that AI agents add on their own; allow them only when a human says so.";

#[derive(Clone, Copy, PartialEq)]
pub enum Format {
    Text,
    Json,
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
        paths: Vec<PathBuf>,
        format: Format,
        verbose: bool,
    },
    Hook {
        event: ClaudeEvent,
    },
    Init(InitArgs),
    Dotfiles(DotfilesArgs),
    Print {
        what: PrintWhat,
        command: String,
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

const SUBS: &[Sub] = &[
    Sub {
        name: "check",
        about: "Report every comment in these files or directories (exit 1 if any are not allowed)",
        opts: &[
            val("format", "text|json", "Output format [default: text]"),
            Opt { long: "verbose", short: Some('v'), value: None, help: "Also list comments that are allowed and why" },
        ],
        args: &[("PATH", "Files or directories to check [default: the current directory]")],
        many: true,
    },
    Sub {
        name: "hook",
        about: "Entry points for Claude Code hooks (reads hook JSON on stdin)",
        opts: &[],
        args: &[
            ("AGENT", "claude"),
            ("EVENT", "pre-tool-use|user-prompt-submit|stop|config-change|session-start"),
        ],
        many: false,
    },
    Sub {
        name: "init",
        about: "Write the global config (if missing) and add the hooks to your Claude Code user settings",
        opts: &[
            flag("managed", "Install the hooks as Claude Code managed settings instead, for every session on this machine (run with sudo); the agent cannot remove them"),
            val("command", "CMD", "Command used in hooks, e.g. an absolute path [default: the program name]"),
        ],
        args: &[],
        many: false,
    },
    Sub {
        name: "dotfiles",
        about: "Write the global config and the Claude Code user settings into a dotfiles directory (idempotent, no machine-specific paths)",
        opts: &[
            val("layout", "home|chezmoi", "home: files named as in $HOME (stow, yadm, bare repo); chezmoi: chezmoi source names [default: home]"),
            flag("no-claude", "Skip the Claude Code settings file"),
            val("command", "CMD", "Command used in hooks; keep the default so the files work on every machine"),
        ],
        args: &[("DIR", "Directory that mirrors $HOME in your dotfiles repo")],
        many: false,
    },
    Sub {
        name: "print",
        about: "Print the Claude Code hook settings or the global config template to stdout (for home-manager, Nix or templates)",
        opts: &[
            val("command", "CMD", "Command used in hooks [default: the program name]"),
        ],
        args: &[("WHAT", "claude-settings|global-config")],
        many: false,
    },
    Sub { name: "doctor", about: "Check that the hooks and the global config are set up", opts: &[], args: &[], many: false },
    Sub { name: "langs", about: "List supported languages and file extensions", opts: &[], args: &[], many: false },
];

fn top_help() -> String {
    let mut s = format!("{ABOUT}\n\nUsage: {NAME} [--root DIR] <COMMAND>\n\nCommands:\n");
    for sub in SUBS {
        _ = writeln!(s, "  {:<10} {}", sub.name, sub.about);
    }
    s.push_str("\nOptions:\n      --root <DIR>  Directory that paths are shown relative to [default: the current directory]\n  -h, --help        Print help\n  -V, --version     Print version\n");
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
    s.push_str("      --root <DIR>\n          Directory that paths are shown relative to\n  -h, --help\n          Print help\n");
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
    let command = opts
        .get("command")
        .cloned()
        .unwrap_or_else(|| NAME.to_owned());
    Ok(match name {
        "check" => Cmd::Check {
            paths: pos.iter().map(PathBuf::from).collect(),
            format: format_opt(opts, name)?,
            verbose: has("verbose"),
        },
        "hook" => Cmd::Hook {
            event: hook_event(pos, name)?,
        },
        "init" => Cmd::Init(InitArgs {
            managed: has("managed"),
            command,
        }),
        "dotfiles" => Cmd::Dotfiles(DotfilesArgs {
            dir: PathBuf::from(&pos[0]),
            layout: layout_opt(opts, name)?,
            no_claude: has("no-claude"),
            command,
        }),
        "print" => Cmd::Print {
            what: print_what(pos, name)?,
            command,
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
            &[("text", Format::Text), ("json", Format::Json)],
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
        ],
        name,
    )
}
