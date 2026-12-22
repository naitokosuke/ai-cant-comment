use anyhow::{Context, Result};
use globset::{Glob, GlobSet, GlobSetBuilder};
use regex::Regex;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const DEFAULT_GRANT_TOKEN: &str = "allow-comments";

#[derive(Debug, Clone)]
pub struct RawConfig {
    pub enabled: bool,
    pub only_repos: Vec<String>,
    pub skip_repos: Vec<String>,
    pub include: Vec<String>,
    pub exclude: Vec<String>,
    pub allow_doc_comments: bool,
    pub allow_docstrings: bool,
    pub default_pragmas: bool,
    pub disable_pragmas: Vec<String>,
    pub allow_patterns: Vec<String>,
    pub languages: BTreeMap<String, String>,
    pub grant_token: String,
    pub grant_ttl_minutes: u64,
    pub protected_paths: Vec<String>,
    pub guard_shell: bool,
    pub respect_gitignore: bool,
    pub max_file_bytes: usize,
    pub max_scan_files: usize,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PartialConfig {
    pub enabled: Option<bool>,
    pub only_repos: Option<Vec<String>>,
    pub skip_repos: Option<Vec<String>>,
    pub include: Option<Vec<String>>,
    pub exclude: Option<Vec<String>>,
    pub allow_doc_comments: Option<bool>,
    pub allow_docstrings: Option<bool>,
    pub default_pragmas: Option<bool>,
    pub disable_pragmas: Option<Vec<String>>,
    pub allow_patterns: Option<Vec<String>>,
    pub languages: Option<BTreeMap<String, String>>,
    pub grant_token: Option<String>,
    pub grant_ttl_minutes: Option<u64>,
    pub protected_paths: Option<Vec<String>>,
    pub guard_shell: Option<bool>,
    pub respect_gitignore: Option<bool>,
    pub max_file_bytes: Option<usize>,
    pub max_scan_files: Option<usize>,
}

fn union(dst: &mut Vec<String>, src: Option<Vec<String>>) {
    for v in src.unwrap_or_default() {
        if !dst.contains(&v) {
            dst.push(v);
        }
    }
}

impl RawConfig {
    pub fn apply(&mut self, p: PartialConfig) {
        if let Some(v) = p.enabled {
            self.enabled = v;
        }
        union(&mut self.only_repos, p.only_repos);
        union(&mut self.skip_repos, p.skip_repos);
        if let Some(v) = p.include {
            self.include = v;
        }
        union(&mut self.exclude, p.exclude);
        if let Some(v) = p.allow_doc_comments {
            self.allow_doc_comments = v;
        }
        if let Some(v) = p.allow_docstrings {
            self.allow_docstrings = v;
        }
        if let Some(v) = p.default_pragmas {
            self.default_pragmas = v;
        }
        union(&mut self.disable_pragmas, p.disable_pragmas);
        union(&mut self.allow_patterns, p.allow_patterns);
        self.languages.extend(p.languages.unwrap_or_default());
        if let Some(v) = p.grant_token {
            self.grant_token = v;
        }
        if let Some(v) = p.grant_ttl_minutes {
            self.grant_ttl_minutes = v;
        }
        union(&mut self.protected_paths, p.protected_paths);
        if let Some(v) = p.guard_shell {
            self.guard_shell = v;
        }
        if let Some(v) = p.respect_gitignore {
            self.respect_gitignore = v;
        }
        if let Some(v) = p.max_file_bytes {
            self.max_file_bytes = v;
        }
        if let Some(v) = p.max_scan_files {
            self.max_scan_files = v;
        }
    }
}

impl Default for RawConfig {
    fn default() -> Self {
        RawConfig {
            enabled: true,
            only_repos: vec![],
            skip_repos: vec![],
            include: vec![],
            exclude: vec![
                "**/.git/**".into(),
                "**/node_modules/**".into(),
                "**/vendor/**".into(),
                "**/third_party/**".into(),
                "**/dist/**".into(),
                "**/build/**".into(),
                "**/target/**".into(),
                "**/.venv/**".into(),
                "**/__pycache__/**".into(),
                "**/.direnv/**".into(),
                "**/*.min.js".into(),
                "**/*.min.css".into(),
                "**/*.generated.*".into(),
                "**/*.pb.go".into(),
                "**/*_pb2.py".into(),
                "**/.config/ai-cant-comment/config.toml".into(),
                "**/*dot_config/ai-cant-comment/*config.toml*".into(),
            ],
            allow_doc_comments: false,
            allow_docstrings: false,
            default_pragmas: true,
            disable_pragmas: vec![],
            allow_patterns: vec![],
            languages: BTreeMap::new(),
            grant_token: DEFAULT_GRANT_TOKEN.into(),
            grant_ttl_minutes: 120,
            protected_paths: vec![],
            guard_shell: true,
            respect_gitignore: true,
            max_file_bytes: 2_000_000,
            max_scan_files: 20_000,
        }
    }
}

pub fn self_protected() -> Vec<String> {
    vec![
        "**/.claude/settings.json".into(),
        "**/.claude/settings.local.json".into(),
        "**/.config/ai-cant-comment/**".into(),
        "**/*dot_config/ai-cant-comment/**".into(),
        "**/*dot_claude/*settings*.json*".into(),
        "**/ai-cant-comment.nix".into(),
    ]
}

#[derive(Clone)]
pub struct Pragma {
    pub name: &'static str,
    pub re: Regex,
    pub max_line: Option<usize>,
}

pub fn default_pragmas() -> Result<Vec<Pragma>, regex::Error> {
    let p = |name: &'static str, re: &str| {
        Regex::new(re).map(|re| Pragma {
            name,
            re,
            max_line: None,
        })
    };
    let h = |name: &'static str, re: &str, max_line: usize| {
        Regex::new(re).map(|re| Pragma {
            name,
            re,
            max_line: Some(max_line),
        })
    };
    [
        h("shebang", r"^!", 1),
        h(
            "encoding",
            r"(^-\*-.*coding[:=]|^(vim?|ex):.*(fileencoding|encoding)=|^coding[:=])",
            2,
        ),
        h("copyright", r"(?i)^(copyright\b|\(c\)\s|©)", 3),
        p("spdx", r"^SPDX-(License-Identifier|FileCopyrightText):"),
        p(
            "eslint",
            r"^eslint(-disable(-next-line|-line)?|-enable)?(\s|$)",
        ),
        p("prettier", r"^prettier-ignore\b"),
        p("biome", r"^biome-ignore\b"),
        p("typescript", r"^@ts-(ignore|expect-error|nocheck|check)\b"),
        p("triple-slash", r"^<(reference|amd-module|amd-dependency)\b"),
        p(
            "coverage",
            r"^(istanbul|c8|v8|node:coverage)\s+(ignore|disable|enable)\b",
        ),
        p(
            "bundler",
            r"^(webpack[A-Z]\w*\s*:|@vite-ignore\b|[#@]__(PURE|NO_SIDE_EFFECTS|INLINE)__)",
        ),
        p("jsx", r"^@(jsx|jsxImportSource|jsxFrag|jsxRuntime)\s"),
        p("flow", r"^@flow\b"),
        p("license-preserve", r"^@(license|preserve)\b"),
        p("source-map", r"^[#@]\s*source(Mapping)?URL="),
        p("test-env", r"^@(jest|vitest)-environment\b"),
        p("tslint", r"^tslint:(disable|enable)"),
        p("noqa", r"^noqa\b"),
        p("type-ignore", r"^type:\s*ignore\b"),
        p(
            "python-tools",
            r"^(pyright|mypy|pylint|ruff|isort|flake8|pyre-\w+|pytype)\s*:",
        ),
        p("black", r"^fmt:\s*(off|on|skip)\b"),
        p("coverage-py", r"^pragma:\s*no\s*(cover|branch)\b"),
        p("go-directive", r"^go:[a-z]+\b"),
        p("go-build", r"^\+build\s"),
        p("go-generated", r"^Code generated .* DO NOT EDIT\.?$"),
        p("generated", r"^@generated\b"),
        p("nolint", r"^nolint\b"),
        p("staticcheck", r"^lint:(ignore|file-ignore)\b"),
        p("nosec", r"^#?nosec\b"),
        p("sonar", r"^NOSONAR\b"),
        p("rubocop", r"^rubocop:(disable|enable|todo)\b"),
        p(
            "ruby-magic",
            r"^(frozen_string_literal|typed|warn_indent|shareable_constant_value)\s*:",
        ),
        p("shellcheck", r"^(shellcheck|shfmt)\s"),
        p("clang-format", r"^clang-format\s+(off|on)\b"),
        p("clang-tidy", r"^NOLINT(NEXTLINE|BEGIN|END)?\b"),
        p("cppcheck", r"^cppcheck-suppress\b"),
        p(
            "intellij",
            r"^(@formatter:(off|on)|noinspection\b|language=)",
        ),
        p("swiftlint", r"^swiftlint:(disable|enable)\b"),
        p("ktlint", r"^ktlint-(disable|enable)\b"),
        p(
            "php-tools",
            r"^(phpcs:(ignore|disable|enable)|@phpstan-ignore|@psalm-)",
        ),
        p("spell", r"^(cspell|spell-checker)\s*:"),
        p("yaml-ls", r"^yaml-language-server:"),
        p("tflint", r"^tflint-ignore:"),
        p("checkov", r"^checkov:skip="),
        p("jscpd", r"^jscpd:ignore"),
    ]
    .into_iter()
    .collect()
}

#[derive(Clone)]
pub struct Config {
    pub raw: RawConfig,
    include: Option<GlobSet>,
    exclude: GlobSet,
    protected: GlobSet,
    self_protected: GlobSet,
    only: GlobSet,
    skip: GlobSet,
    pub pragmas: Vec<Pragma>,
    pub allow_patterns: Vec<Regex>,
}

fn build_globs(pats: &[String]) -> Result<GlobSet> {
    let mut b = GlobSetBuilder::new();
    for p in pats {
        b.add(Glob::new(p).with_context(|| format!("invalid glob: {p}"))?);
        if !p.contains('/') && !p.starts_with("**") {
            b.add(Glob::new(&format!("**/{p}"))?);
        }
    }
    Ok(b.build()?)
}

fn dir_globs(pats: &[String]) -> Result<GlobSet> {
    let mut b = GlobSetBuilder::new();
    for p in pats {
        let e = expand_tilde(p).to_string_lossy().replace('\\', "/");
        let e = e.trim_end_matches('/').to_owned();
        b.add(Glob::new(&e).with_context(|| format!("invalid directory glob: {p}"))?);
        if !e.ends_with("**") {
            b.add(Glob::new(&format!("{e}/**"))?);
        }
    }
    Ok(b.build()?)
}

impl Config {
    pub fn from_raw(raw: RawConfig) -> Result<Config> {
        let include = if raw.include.is_empty() {
            None
        } else {
            Some(build_globs(&raw.include)?)
        };
        let exclude = build_globs(&raw.exclude)?;
        let mut protected = self_protected();
        protected.extend(raw.protected_paths.iter().cloned());
        let protected = build_globs(&protected)?;
        let self_protected = build_globs(&self_protected())?;
        let pragmas = if raw.default_pragmas {
            default_pragmas()?
                .into_iter()
                .filter(|p| !raw.disable_pragmas.iter().any(|d| d == p.name))
                .collect()
        } else {
            vec![]
        };
        let allow_patterns = raw
            .allow_patterns
            .iter()
            .map(|p| Regex::new(p).with_context(|| format!("invalid allow_patterns regex: {p}")))
            .collect::<Result<Vec<_>>>()?;
        Ok(Config {
            include,
            exclude,
            protected,
            self_protected,
            only: dir_globs(&raw.only_repos)?,
            skip: dir_globs(&raw.skip_repos)?,
            pragmas,
            allow_patterns,
            raw,
        })
    }

    pub fn load() -> Result<Config> {
        let mut raw = RawConfig::default();
        if let Some(g) = global_config_path().filter(|p| p.is_file()) {
            raw.apply(parse_partial(&g)?);
        }
        Config::from_raw(raw)
    }

    pub fn off_for(&self, path: &Path) -> Option<String> {
        if !self.raw.enabled {
            return Some("enabled = false in the global config".into());
        }
        let candidates = [
            path.to_path_buf(),
            std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf()),
        ];
        if !self.raw.only_repos.is_empty() && !candidates.iter().any(|c| self.only.is_match(c)) {
            return Some(
                "it is not under a directory listed in only_repos of the global config".into(),
            );
        }
        if candidates.iter().any(|c| self.skip.is_match(c)) {
            return Some(
                "it is under a directory listed in skip_repos of the global config".into(),
            );
        }
        None
    }

    pub fn is_checked(&self, key: &Path) -> bool {
        let key = &match_key(key);
        if self.exclude.is_match(key) {
            return false;
        }
        match &self.include {
            Some(inc) => inc.is_match(key),
            None => true,
        }
    }

    pub fn is_excluded_dir(&self, key: &Path) -> bool {
        let key = &match_key(key);
        self.exclude.is_match(key) || self.exclude.is_match(key.join("_"))
    }

    pub fn is_protected(&self, key: &Path, on: bool) -> bool {
        if on {
            self.protected.is_match(key)
        } else {
            self.self_protected.is_match(key)
        }
    }

    pub fn pragma_match(&self, body: &str, line: usize, start: usize) -> Option<String> {
        for p in &self.pragmas {
            if let Some(max) = p.max_line {
                if line > max {
                    continue;
                }
            }
            if p.name == "shebang" && start != 0 {
                continue;
            }
            if p.re.is_match(body) {
                return Some(p.name.to_owned());
            }
        }
        for r in &self.allow_patterns {
            if r.is_match(body) {
                return Some(format!("allow_patterns:{}", r.as_str()));
            }
        }
        None
    }
}

fn match_key(key: &Path) -> PathBuf {
    if key.is_absolute() {
        if let Some(rest) = home().and_then(|h| key.strip_prefix(h).ok().map(Path::to_path_buf)) {
            return rest;
        }
    }
    key.to_path_buf()
}

pub fn key(root: &Path, path: &Path) -> PathBuf {
    path.strip_prefix(root)
        .map_or_else(|_| path.to_path_buf(), Path::to_path_buf)
}

fn parse_partial(path: &Path) -> Result<PartialConfig> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))?;
    toml::from_str(&text).with_context(|| format!("failed to parse {}", path.display()))
}

pub fn home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
}

pub fn xdg_config_home() -> Option<PathBuf> {
    match std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
    {
        Some(p) if p.is_absolute() => Some(p),
        _ => home().map(|h| h.join(".config")),
    }
}

pub fn global_config_dir() -> Option<PathBuf> {
    xdg_config_home().map(|d| d.join("ai-cant-comment"))
}

pub fn global_config_path() -> Option<PathBuf> {
    global_config_dir().map(|d| d.join("config.toml"))
}

pub fn expand_tilde(p: &str) -> PathBuf {
    if p == "~" {
        return home().unwrap_or_else(|| PathBuf::from(p));
    }
    if let Some(rest) = p.strip_prefix("~/") {
        if let Some(h) = home() {
            return h.join(rest);
        }
    }
    PathBuf::from(p)
}
