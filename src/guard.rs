use crate::shell::{self, Simple, Word};
use regex::Regex;

pub struct Rule {
    pub re: Regex,
    pub reason: &'static str,
    pub unless_followed_by: Option<Regex>,
}

const LAUNCHERS: &str = "exec|nohup|nice|time|setsid|sudo|caffeinate|xargs|env|timeout|script|watch|unbuffer|stdbuf|npx|bunx|pnpx|uvx|dlx";
const MORE_LAUNCHERS: &[&str] = &[
    "doas",
    "command",
    "builtin",
    "busybox",
    "noglob",
    "nocorrect",
    "npm",
    "pnpm",
    "yarn",
    "flock",
    "ionice",
    "taskset",
    "chronic",
    "su",
    "runuser",
    "node",
    "nodejs",
    "bun",
    "deno",
    "tsx",
];
const STRING_RUNNERS: &[&str] = &["watch", "script", "flock", "su", "runuser"];
const SHELLS: &[&str] = &["sh", "bash", "zsh", "dash", "ksh", "mksh", "ash", "fish"];
const INTERPRETERS: &str = r"^(python[0-9.]*|pypy[0-9.]*|node(js)?|deno|bun|tsx|ts-node|ruby|perl[0-9.]*|php[0-9.]*|lua(jit)?[0-9.]*|Rscript|osascript|g?awk|mawk|nawk|tclsh|pwsh|powershell|julia|elixir|guile|racket|groovy|jshell)$";
const KEYWORDS: &[&str] = &[
    "!", "{", "}", "if", "then", "else", "elif", "fi", "do", "done", "while", "until",
];
const NOT_COMMANDS: &[&str] = &[
    "case", "esac", "for", "select", "function", "[[", "test", "[",
];
const MAX_DEPTH: usize = 16;

const HUMAN_ONLY: &str = "runs a human-only ai-cant-comment command";
const ENV_OVERRIDES: &str = "sets ai-cant-comment environment overrides";
const GRANT_STORE: &str = "touches ai-cant-comment's grant store";
const SETTINGS: &str = "touches Claude Code settings (hooks)";
const CONFIG_DIR: &str = "changes where Claude Code reads its settings";
const GLOBAL_CONFIG: &str = "touches the global ai-cant-comment config";
const PROGRAM: &str = "removes or replaces the ai-cant-comment program the hooks call";
const HOOKS_OFF: &str = "turns off Claude Code hooks";
const NESTED: &str = "starts a nested Claude Code session without the user's hooks";
const MANAGED: &str = "touches Claude Code managed settings";
const PACKAGE: &str =
    "runs an AI agent from its package, whose prompt would not come from the user";
const LAUNCH: &str = "starts another AI agent, whose prompt would not come from the user";

const GRANT_STORE_PATH: &str = r"ai-cant-comment/(grants|snapshots)|\.local/state/ai-cant-comment";
const SETTINGS_PATH: &str =
    r"(\.|dot_)claude/(\S*/)?settings(\.local)?\.json|dot_claude/\S*settings";
const GLOBAL_CONFIG_PATH: &str = r"(\.|dot_)config/ai-cant-comment|ai-cant-comment\.nix";
const MANAGED_PATH: &str = r"managed-settings|/etc/claude-code|Application Support/ClaudeCode";

fn agent_launch() -> String {
    let agents = crate::ancestry::AGENT_PROGRAMS.join("|");
    format!(
        r#"(?:^|[;&|({{\n]|\$\(|`|\b(?:{LAUNCHERS})\b[^;&|\n]*?\s|\s-c\s*["'])\s*(?:[A-Za-z_][A-Za-z0-9_]*=\S*\s+)*(?:\S*/)?(?:{agents})(?:\s|$|[;&|)"'`])"#
    )
}

fn launch_rule() -> Result<Rule, regex::Error> {
    Ok(Rule {
        re: Regex::new(&agent_launch())?,
        reason: LAUNCH,
        unless_followed_by: Some(Regex::new(r"^\s*(--version|-v|--help|-h)\s*($|[;&|)])")?),
    })
}

pub fn rules() -> Result<Vec<Rule>, regex::Error> {
    let a = |re: &str, reason: &'static str| {
        Regex::new(re).map(|re| Rule {
            re,
            reason,
            unless_followed_by: None,
        })
    };
    [
        a(r"\bai-cant-comment\s+(init|dotfiles|hook)\b", HUMAN_ONLY),
        a(r"\bAI_CANT_COMMENT_[A-Z_]+", ENV_OVERRIDES),
        a(GRANT_STORE_PATH, GRANT_STORE),
        a(SETTINGS_PATH, SETTINGS),
        a(r"CLAUDE_CONFIG_DIR", CONFIG_DIR),
        a(GLOBAL_CONFIG_PATH, GLOBAL_CONFIG),
        a(
            r"\bcargo\s+uninstall\b[^;&|\n]*\bai-cant-comment\b|\b(rm|mv|unlink|chmod|ln)\b[^;&|\n]*(^|[\s/])ai-cant-comment([\s;&|)]|$)",
            PROGRAM,
        ),
        a(r"disableAllHooks", HOOKS_OFF),
        a(
            r"\bclaude\b[^;&|\n]*\s--(bare|settings|setting-sources)\b",
            NESTED,
        ),
        a(MANAGED_PATH, MANAGED),
        a(
            r"@anthropic-ai/claude-code|claude-code/cli\.m?js|@openai/codex|@google/gemini-cli",
            PACKAGE,
        ),
    ]
    .into_iter()
    .chain(std::iter::once(launch_rule()))
    .collect()
}

fn matches(rule: &Rule, command: &str) -> bool {
    let Some(unless) = &rule.unless_followed_by else {
        return rule.re.is_match(command);
    };
    rule.re
        .find_iter(command)
        .any(|m| !unless.is_match(command.get(m.end()..).unwrap_or("")))
}

pub fn check_text(command: &str) -> Result<Option<&'static str>, regex::Error> {
    Ok(Guard::new()?.text(command))
}

pub fn check(command: &str) -> Result<Option<&'static str>, regex::Error> {
    let g = Guard::new()?;
    if g.hooks_off.is_match(command) {
        return Ok(Some(HOOKS_OFF));
    }
    Ok(g.shell(command, 0))
}

struct Guard {
    text: Vec<Rule>,
    targets: Vec<(Regex, &'static str)>,
    env: Vec<(Regex, &'static str)>,
    package: Regex,
    interpreter: Regex,
    hooks_off: Regex,
}

fn program(text: &str) -> &str {
    let t = text.trim_matches(|c| matches!(c, '$' | '(' | ')' | '`'));
    let last = t.split_whitespace().last().unwrap_or(t);
    last.rsplit('/').next().unwrap_or(last)
}

fn assignment(text: &str) -> Option<&str> {
    let (name, _) = text.split_once('=')?;
    let mut chars = name.chars();
    let first = chars.next()?;
    ((first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_'))
    .then_some(name)
}

fn is_option(text: &str) -> bool {
    text.len() > 1 && text.starts_with('-')
}

fn short_flags(text: &str) -> &str {
    let Some(flags) = text.strip_prefix('-').filter(|f| !f.starts_with('-')) else {
        return "";
    };
    let end = flags
        .find(|c: char| !c.is_ascii_alphabetic())
        .unwrap_or(flags.len());
    flags.get(..end).unwrap_or("")
}

fn operands(args: &[Word]) -> Vec<&str> {
    let mut out = Vec::new();
    let mut opts = true;
    for t in args.iter().map(|a| a.text.as_str()) {
        if opts && t == "--" {
            opts = false;
        } else if opts && is_option(t) {
            if let Some((_, v)) = t.strip_prefix("--").and_then(|o| o.split_once('=')) {
                out.push(v);
            }
        } else {
            out.push(t);
        }
    }
    out
}

fn destination(args: &[Word]) -> Vec<&str> {
    for (k, t) in args.iter().map(|a| a.text.as_str()).enumerate() {
        if let Some(v) = t.strip_prefix("--target-directory=") {
            return vec![v];
        }
        if t == "-t" || t == "--target-directory" {
            return args
                .get(k + 1)
                .map(|a| a.text.as_str())
                .into_iter()
                .collect();
        }
    }
    operands(args).pop().into_iter().collect()
}

fn in_place(args: &[Word]) -> bool {
    args.iter()
        .any(|a| a.text.starts_with("--in-place") || short_flags(&a.text).contains('i'))
}

fn sed_files(args: &[Word]) -> Vec<&str> {
    let mut out = Vec::new();
    let mut script = false;
    let mut skip = false;
    let mut opts = true;
    for t in args.iter().map(|a| a.text.as_str()) {
        if skip {
            skip = false;
        } else if opts && t == "--" {
            opts = false;
        } else if opts && is_option(t) {
            if t.starts_with("--expression=") || t.starts_with("--file=") {
                script = true;
            } else if t == "--expression" || t == "--file" || short_flags(t).ends_with(['e', 'f']) {
                script = true;
                skip = true;
            }
        } else {
            out.push(t);
        }
    }
    if !script && !out.is_empty() {
        out.remove(0);
    }
    out
}

fn option_values<'a>(args: &'a [Word], names: &[&str]) -> Vec<&'a str> {
    let mut out = Vec::new();
    for (k, t) in args.iter().map(|a| a.text.as_str()).enumerate() {
        if names.contains(&t) {
            out.extend(args.get(k + 1).map(|a| a.text.as_str()));
        } else if let Some((name, v)) = t.split_once('=') {
            if names.contains(&name) {
                out.push(v);
            }
        }
    }
    out
}

fn find_execs(args: &[Word]) -> Vec<&[Word]> {
    let mut out = Vec::new();
    let mut k = 0;
    while k < args.len() {
        if args
            .get(k)
            .is_some_and(|a| matches!(a.text.as_str(), "-exec" | "-execdir" | "-ok" | "-okdir"))
        {
            let rest = args.get(k + 1..).unwrap_or_default();
            let end = rest
                .iter()
                .position(|a| a.text == ";" || a.text == "+")
                .unwrap_or(rest.len());
            out.push(rest.get(..end).unwrap_or_default());
            k += end + 1;
        }
        k += 1;
    }
    out
}

fn find_targets(args: &[Word]) -> Vec<&str> {
    let starts = args
        .iter()
        .map(|a| a.text.as_str())
        .take_while(|t| !t.starts_with('-') && !matches!(*t, "(" | "!"));
    let mut out = option_values(args, &["-fprint", "-fprint0", "-fprintf", "-fls"]);
    let deletes = args.iter().any(|a| a.text == "-delete")
        || find_execs(args).into_iter().any(|sub| {
            sub.split_first().is_some_and(|(cmd, rest)| {
                write_targets(program(&cmd.text), rest)
                    .iter()
                    .any(|t| t.contains("{}"))
            })
        });
    if deletes {
        out.extend(starts);
    }
    out
}

fn write_targets<'a>(name: &str, args: &'a [Word]) -> Vec<&'a str> {
    match name {
        "rm" | "rmdir" | "unlink" | "shred" | "srm" | "trash" | "mv" | "ln" | "link" | "tee"
        | "touch" | "truncate" | "chmod" | "chown" | "chgrp" | "chflags" | "chattr" | "xattr"
        | "setfacl" | "sponge" | "patch" | "ed" | "ex" | "vi" | "vim" | "nvim" | "nano"
        | "emacs" | "code" | "subl" => operands(args),
        "cp" | "install" | "rsync" | "scp" | "ditto" => destination(args),
        "sed" | "gsed" if in_place(args) => sed_files(args),
        "perl" | "ruby" if in_place(args) => operands(args),
        "dd" => args
            .iter()
            .filter_map(|a| a.text.strip_prefix("of="))
            .collect(),
        "curl" => option_values(args, &["-o", "--output"]),
        "wget" => option_values(args, &["-O", "--output-document"]),
        "find" => find_targets(args),
        _ => Vec::new(),
    }
}

fn shell_code(args: &[Word]) -> Option<&str> {
    let mut flag = false;
    for (k, t) in args.iter().map(|a| a.text.as_str()).enumerate() {
        if t == "--command" {
            return args.get(k + 1).map(|a| a.text.as_str());
        }
        if let Some(code) = t.strip_prefix("--command=") {
            return Some(code);
        }
        if is_option(t) || t.starts_with('+') {
            flag |= short_flags(t).contains('c');
        } else if flag {
            return Some(t);
        } else {
            return None;
        }
    }
    None
}

fn shell_reads_input(args: &[Word]) -> bool {
    shell_code(args).is_none()
        && (args.iter().all(|a| is_option(&a.text))
            || args.iter().any(|a| short_flags(&a.text).contains('s')))
}

fn interpreter_code(args: &[Word], awk: bool) -> (Vec<&str>, bool) {
    let mut code = Vec::new();
    let mut take = false;
    for t in args.iter().map(|a| a.text.as_str()) {
        if take {
            code.push(t);
            take = false;
        } else if t == "-" {
            return (code, true);
        } else if let Some(long) = t.strip_prefix("--") {
            match long.split_once('=') {
                Some(("eval" | "command" | "print" | "exec" | "execute", v)) => code.push(v),
                Some(_) => {}
                None => take = matches!(long, "eval" | "command" | "print" | "exec" | "execute"),
            }
        } else if is_option(t) {
            take = short_flags(t).ends_with(['c', 'e', 'E', 'p', 'r']);
        } else {
            if awk && code.is_empty() {
                code.push(t);
            }
            return (code, false);
        }
    }
    let stdin = code.is_empty();
    (code, stdin)
}

impl Guard {
    fn new() -> Result<Guard, regex::Error> {
        Ok(Guard {
            text: rules()?,
            targets: vec![
                (Regex::new(GRANT_STORE_PATH)?, GRANT_STORE),
                (Regex::new(SETTINGS_PATH)?, SETTINGS),
                (Regex::new(GLOBAL_CONFIG_PATH)?, GLOBAL_CONFIG),
                (Regex::new(MANAGED_PATH)?, MANAGED),
            ],
            env: vec![
                (Regex::new(r"^AI_CANT_COMMENT_[A-Z_]+$")?, ENV_OVERRIDES),
                (Regex::new(r"^CLAUDE_CONFIG_DIR$")?, CONFIG_DIR),
            ],
            package: Regex::new(
                r"(^|:)(@anthropic-ai/claude-code|@openai/codex|@google/gemini-cli)(@\S*)?$|claude-code/cli\.m?js$",
            )?,
            interpreter: Regex::new(INTERPRETERS)?,
            hooks_off: Regex::new(r#"disableAllHooks["']?\s*[:=]+\s*true\b"#)?,
        })
    }

    fn text(&self, t: &str) -> Option<&'static str> {
        self.text.iter().find(|r| matches(r, t)).map(|r| r.reason)
    }

    fn target(&self, t: &str) -> Option<&'static str> {
        self.targets
            .iter()
            .find(|(re, _)| re.is_match(t))
            .map(|(_, reason)| *reason)
            .or_else(|| (program(t) == "ai-cant-comment").then_some(PROGRAM))
    }

    fn env_name(&self, name: &str) -> Option<&'static str> {
        self.env
            .iter()
            .find(|(re, _)| re.is_match(name))
            .map(|(_, reason)| *reason)
    }

    fn shell(&self, src: &str, depth: usize) -> Option<&'static str> {
        let Some(script) = (depth <= MAX_DEPTH).then(|| shell::parse(src)).flatten() else {
            return self.text(src);
        };
        script
            .nested
            .iter()
            .find_map(|n| self.shell(n, depth + 1))
            .or_else(|| {
                script
                    .pipelines
                    .iter()
                    .find_map(|p| self.pipeline(p, depth))
            })
    }

    fn pipeline(&self, stages: &[Simple], depth: usize) -> Option<&'static str> {
        stages.iter().enumerate().find_map(|(k, cmd)| {
            cmd.writes
                .iter()
                .find_map(|w| self.target(&w.text))
                .or_else(|| self.command(&cmd.words, &cmd.input, depth, true))
                .or_else(|| {
                    self.runs_input(&cmd.words)
                        .then(|| stages.get(..k).unwrap_or_default())
                        .into_iter()
                        .flatten()
                        .flat_map(|prev| {
                            prev.words
                                .iter()
                                .map(|w| w.text.as_str())
                                .chain(prev.input.iter().map(String::as_str))
                        })
                        .find_map(|t| self.text(t))
                })
        })
    }

    fn runs_input(&self, words: &[Word]) -> bool {
        let start = words
            .iter()
            .position(|w| {
                w.quoted || !(KEYWORDS.contains(&w.text.as_str()) || assignment(&w.text).is_some())
            })
            .unwrap_or(words.len());
        let words = words.get(start..).unwrap_or_default();
        let wrapped = words
            .split_first()
            .is_some_and(|(first, args)| launches(program(&first.text), args));
        let candidates = if wrapped { words.len() } else { 1 };
        words.iter().take(candidates).enumerate().any(|(k, w)| {
            let name = program(&w.text);
            let args = words.get(k + 1..).unwrap_or_default();
            name == "xargs"
                || (SHELLS.contains(&name) && shell_reads_input(args))
                || (self.interpreter.is_match(name)
                    && interpreter_code(args, name.ends_with("awk")).1)
        })
    }

    fn command(
        &self,
        words: &[Word],
        input: &[String],
        depth: usize,
        expand: bool,
    ) -> Option<&'static str> {
        let start = words
            .iter()
            .position(|w| w.quoted || !KEYWORDS.contains(&w.text.as_str()))?;
        let words = words.get(start..).unwrap_or_default();
        let assigned = words
            .iter()
            .take_while(|w| assignment(&w.text).is_some())
            .count();
        if let Some(r) = words
            .get(..assigned)
            .unwrap_or_default()
            .iter()
            .find_map(|w| self.env_name(assignment(&w.text)?))
        {
            return Some(r);
        }
        let (first, args) = words.get(assigned..).unwrap_or_default().split_first()?;
        if !first.quoted && NOT_COMMANDS.contains(&first.text.as_str()) {
            return None;
        }
        let name = program(&first.text);
        self.package
            .is_match(&first.text)
            .then_some(PACKAGE)
            .or_else(|| self.program_rule(name, args))
            .or_else(|| {
                write_targets(name, args)
                    .into_iter()
                    .find_map(|t| self.target(t))
            })
            .or_else(|| self.code(name, args, input, depth))
            .or_else(|| {
                (expand && launches(name, args))
                    .then(|| self.launched(name, args, input, depth))
                    .flatten()
            })
    }

    fn program_rule(&self, name: &str, args: &[Word]) -> Option<&'static str> {
        let texts = || args.iter().map(|a| a.text.as_str());
        if name == "ai-cant-comment"
            && texts()
                .find(|t| !is_option(t))
                .is_some_and(|t| matches!(t, "init" | "dotfiles" | "hook"))
        {
            return Some(HUMAN_ONLY);
        }
        if name == "cargo"
            && texts().next() == Some("uninstall")
            && texts().any(|t| t == "ai-cant-comment")
        {
            return Some(PROGRAM);
        }
        if crate::ancestry::AGENT_PROGRAMS.contains(&name) {
            if name == "claude"
                && texts().any(|t| {
                    matches!(
                        t.split('=').next(),
                        Some("--bare" | "--settings" | "--setting-sources")
                    )
                })
            {
                return Some(NESTED);
            }
            let info = matches!(
                texts().collect::<Vec<_>>().as_slice(),
                ["--version" | "-v" | "--help" | "-h"]
            );
            return (!info).then_some(LAUNCH);
        }
        if matches!(
            name,
            "export"
                | "declare"
                | "typeset"
                | "local"
                | "readonly"
                | "env"
                | "set"
                | "setenv"
                | "launchctl"
        ) {
            return texts().find_map(|t| self.env_name(t.split('=').next().unwrap_or(t)));
        }
        None
    }

    fn code(
        &self,
        name: &str,
        args: &[Word],
        input: &[String],
        depth: usize,
    ) -> Option<&'static str> {
        if SHELLS.contains(&name) {
            if let Some(code) = shell_code(args) {
                return self.shell(code, depth + 1);
            }
            if shell_reads_input(args) {
                return input.iter().find_map(|b| self.shell(b, depth + 1));
            }
            return None;
        }
        if name == "eval" {
            let joined = args
                .iter()
                .map(|a| a.text.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            return self.shell(&joined, depth + 1);
        }
        if name == "find" {
            return find_execs(args)
                .into_iter()
                .find_map(|sub| self.command(sub, &[], depth + 1, true));
        }
        if self.interpreter.is_match(name) {
            let (code, stdin) = interpreter_code(args, name.ends_with("awk"));
            return code
                .into_iter()
                .chain(if stdin { input } else { &[] }.iter().map(String::as_str))
                .find_map(|t| self.text(t));
        }
        None
    }

    fn launched(
        &self,
        name: &str,
        args: &[Word],
        input: &[String],
        depth: usize,
    ) -> Option<&'static str> {
        args.iter().enumerate().find_map(|(k, w)| {
            if w.text.contains(char::is_whitespace) {
                STRING_RUNNERS
                    .contains(&name)
                    .then(|| self.shell(&w.text, depth + 1))
                    .flatten()
            } else {
                self.command(args.get(k..).unwrap_or_default(), input, depth + 1, false)
            }
        })
    }
}

fn launches(name: &str, args: &[Word]) -> bool {
    if name == "command"
        && args
            .first()
            .is_some_and(|a| matches!(a.text.as_str(), "-v" | "-V"))
    {
        return false;
    }
    LAUNCHERS.split('|').any(|l| l == name) || MORE_LAUNCHERS.contains(&name)
}

pub fn message(reason: &str) -> String {
    format!(
        "BLOCKED by ai-cant-comment: this shell command {reason}. These files and switches are reserved for the human user, \
because they control the rule that forbids agents from adding comments. Do not try another way around it. \
If you really need this, stop and ask the user to do it themselves."
    )
}
