use regex::Regex;

pub struct Rule {
    pub re: Regex,
    pub reason: &'static str,
    pub unless_followed_by: Option<Regex>,
}

const LAUNCHERS: &str = "exec|nohup|nice|time|setsid|sudo|caffeinate|xargs|env|timeout|script|watch|unbuffer|stdbuf|npx|bunx|pnpx|uvx|dlx";

fn agent_launch() -> String {
    let agents = crate::ancestry::AGENT_PROGRAMS.join("|");
    format!(
        r#"(?:^|[;&|({{\n]|\$\(|`|\b(?:{LAUNCHERS})\b[^;&|\n]*?\s|\s-c\s*["'])\s*(?:[A-Za-z_][A-Za-z0-9_]*=\S*\s+)*(?:\S*/)?(?:{agents})(?:\s|$|[;&|)"'`])"#
    )
}

fn launch_rule() -> Result<Rule, regex::Error> {
    Ok(Rule {
        re: Regex::new(&agent_launch())?,
        reason: "starts another AI agent, whose prompt would not come from the user",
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
        a(
            r"\bai-cant-comment\s+(init|dotfiles|hook)\b",
            "runs a human-only ai-cant-comment command",
        ),
        a(
            r"\bAI_CANT_COMMENT_[A-Z_]+",
            "sets ai-cant-comment environment overrides",
        ),
        a(
            r"ai-cant-comment/(grants|snapshots)|\.local/state/ai-cant-comment",
            "touches ai-cant-comment's grant store",
        ),
        a(
            r"(\.|dot_)claude/(\S*/)?settings(\.local)?\.json|dot_claude/\S*settings",
            "touches Claude Code settings (hooks)",
        ),
        a(
            r"CLAUDE_CONFIG_DIR",
            "changes where Claude Code reads its settings",
        ),
        a(
            r"(\.|dot_)config/ai-cant-comment|ai-cant-comment\.nix",
            "touches the global ai-cant-comment config",
        ),
        a(
            r"\bcargo\s+uninstall\b[^;&|\n]*\bai-cant-comment\b|\b(rm|mv|unlink|chmod|ln)\b[^;&|\n]*(^|[\s/])ai-cant-comment([\s;&|)]|$)",
            "removes or replaces the ai-cant-comment program the hooks call",
        ),
        a(r"disableAllHooks", "turns off Claude Code hooks"),
        a(
            r"\bclaude\b[^;&|\n]*\s--(bare|settings|setting-sources)\b",
            "starts a nested Claude Code session without the user's hooks",
        ),
        a(
            r"managed-settings|/etc/claude-code|Application Support/ClaudeCode",
            "touches Claude Code managed settings",
        ),
        a(
            r"@anthropic-ai/claude-code|claude-code/cli\.m?js|@openai/codex|@google/gemini-cli",
            "runs an AI agent from its package, whose prompt would not come from the user",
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

pub fn check(command: &str) -> Result<Option<&'static str>, regex::Error> {
    Ok(rules()?
        .into_iter()
        .find(|r| matches(r, command))
        .map(|r| r.reason))
}

pub fn message(reason: &str) -> String {
    format!(
        "BLOCKED by ai-cant-comment: this shell command {reason}. These files and switches are reserved for the human user, \
because they control the rule that forbids agents from adding comments. Do not try another way around it. \
If you really need this, stop and ask the user to do it themselves."
    )
}
