use regex::Regex;

pub struct Rule {
    pub re: Regex,
    pub reason: &'static str,
    pub always: bool,
}

pub fn rules() -> Result<Vec<Rule>, regex::Error> {
    let a = |re: &str, reason: &'static str| {
        Regex::new(re).map(|re| Rule {
            re,
            reason,
            always: true,
        })
    };
    let r = |re: &str, reason: &'static str| {
        Regex::new(re).map(|re| Rule {
            re,
            reason,
            always: false,
        })
    };
    [
        r(r"--no-verify\b", "bypasses git hooks (--no-verify)"),
        r(
            r"\bgit\b[^;&|\n]*\bcommit\b[^;&|\n]*\s-[A-Za-z]*n[A-Za-z]*\b",
            "bypasses git hooks (git commit -n)",
        ),
        a(r"core\.hooks[Pp]ath", "changes where git looks for hooks"),
        r(r"\.git/hooks", "touches git hooks"),
        a(
            r"\.ai-cant-comment(\.toml|-approved)\b",
            "touches ai-cant-comment config or the approval ledger",
        ),
        a(
            r"\bai-cant-comment\s+(approve|init|install|grant|ledger|dotfiles)\b",
            "runs a human-only ai-cant-comment command",
        ),
        a(
            r"\bAI_CANT_COMMENT_[A-Z_]+",
            "sets ai-cant-comment environment overrides",
        ),
        a(
            r"ai-cant-comment/(grants|baselines)|\.local/state/ai-cant-comment",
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
            r"(\.|dot_)config/(\S*/)?git/(\S*/)?(hooks|config)\b|\.gitconfig\b|dot_gitconfig",
            "touches the global git config or global git hooks",
        ),
        a(
            r"\bgit\b[^;&|\n]*\bconfig\b[^;&|\n]*\b(include(If)?\.|--remove-section\s+core\b)",
            "changes which git config files are loaded",
        ),
        r(
            r"(^|[\s;&|(])(SKIP|HUSKY|LEFTHOOK|PRE_COMMIT_ALLOW_NO_CONFIG)=",
            "disables commit hooks through the environment",
        ),
        r(
            r"(^|[\s;&|(])(export\s+)?(HOME|XDG_CONFIG_HOME|XDG_STATE_HOME|GIT_CONFIG_GLOBAL|GIT_CONFIG_SYSTEM|GIT_CONFIG_NOSYSTEM|GIT_CONFIG_PARAMETERS|GIT_CONFIG_COUNT|GIT_CONFIG_KEY_\d+)=",
            "changes which config files git and ai-cant-comment read",
        ),
        r(
            r"\benv\b[^;&|\n]*\s(-i|--ignore-environment|-u|--unset)\b",
            "runs a command with a stripped environment",
        ),
        r(r"\bpre-commit\s+uninstall\b", "uninstalls commit hooks"),
        a(
            r"\bcargo\s+uninstall\b[^;&|\n]*\bai-cant-comment\b|\b(rm|mv|unlink|chmod|ln)\b[^;&|\n]*(^|[\s/])ai-cant-comment([\s;&|)]|$)",
            "removes or replaces the ai-cant-comment program the hooks call",
        ),
        a(r"disableAllHooks", "turns off Claude Code hooks"),
        a(
            r"\bclaude\b[^;&|\n]*\s--(bare|settings|setting-sources)\b",
            "starts a nested Claude Code session without the project's hooks",
        ),
        a(
            r"managed-settings|/etc/claude-code|Application Support/ClaudeCode",
            "touches Claude Code managed settings",
        ),
    ]
    .into_iter()
    .collect()
}

pub fn check(command: &str, enabled: bool) -> Result<Option<&'static str>, regex::Error> {
    Ok(rules()?
        .into_iter()
        .filter(|r| enabled || r.always)
        .find(|r| r.re.is_match(command))
        .map(|r| r.reason))
}

pub fn message(reason: &str) -> String {
    format!(
        "BLOCKED by ai-cant-comment: this shell command {reason}. These files and switches are reserved for the human user, \
because they control the rule that forbids agents from adding comments. Do not try another way around it. \
If you really need this, stop and ask the user to do it themselves."
    )
}
