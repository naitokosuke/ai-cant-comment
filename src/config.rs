use anyhow::{Context, Result};
use globset::{Glob, GlobSet, GlobSetBuilder};
use regex::Regex;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const CONFIG_FILE: &str = ".ai-cant-comment.toml";
pub const DEFAULT_LEDGER: &str = ".ai-cant-comment-approved";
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
    pub ledger: String,
    pub grant_token: String,
    pub grant_ttl_minutes: u64,
    pub protected_paths: Vec<String>,
    pub guard_shell: bool,
    pub max_file_bytes: usize,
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
    pub ledger: Option<String>,
    pub grant_token: Option<String>,
    pub grant_ttl_minutes: Option<u64>,
    pub protected_paths: Option<Vec<String>>,
    pub guard_shell: Option<bool>,
    pub max_file_bytes: Option<usize>,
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
        if let Some(v) = p.ledger {
            self.ledger = v;
        }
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
        if let Some(v) = p.max_file_bytes {
            self.max_file_bytes = v;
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
                "**/node_modules/**".into(),
                "**/vendor/**".into(),
                "**/third_party/**".into(),
                "**/dist/**".into(),
                "**/build/**".into(),
                "**/target/**".into(),
                "**/*.min.js".into(),
                "**/*.min.css".into(),
                "**/*.generated.*".into(),
                "**/*.pb.go".into(),
                "**/*_pb2.py".into(),
                CONFIG_FILE.into(),
                "**/.config/ai-cant-comment/config.toml".into(),
                "**/*dot_config/ai-cant-comment/*config.toml*".into(),
            ],
            allow_doc_comments: false,
            allow_docstrings: false,
            default_pragmas: true,
            disable_pragmas: vec![],
            allow_patterns: vec![],
            languages: BTreeMap::new(),
            ledger: DEFAULT_LEDGER.into(),
            grant_token: DEFAULT_GRANT_TOKEN.into(),
            grant_ttl_minutes: 120,
            protected_paths: default_protected(),
            guard_shell: true,
            max_file_bytes: 2_000_000,
        }
    }
}

pub fn self_protected() -> Vec<String> {
    vec![
        CONFIG_FILE.into(),
        DEFAULT_LEDGER.into(),
        "**/.claude/settings.json".into(),
        "**/.claude/settings.local.json".into(),
        "**/.config/ai-cant-comment/**".into(),
        "**/*dot_config/ai-cant-comment/**".into(),
        "**/.config/git/hooks/**".into(),
        "**/*dot_config/*git/*hooks/**".into(),
        "**/*dot_claude/*settings*.json*".into(),
        "**/ai-cant-comment.nix".into(),
    ]
}

pub fn default_protected() -> Vec<String> {
    let mut v = self_protected();
    v.extend([
        ".git/**".to_owned(),
        ".husky/**".into(),
        ".pre-commit-config.yaml".into(),
        "lefthook.yml".into(),
        "lefthook.yaml".into(),
        ".github/workflows/ai-cant-comment*.yml".into(),
    ]);
    v
}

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

pub struct Config {
    pub root: PathBuf,
    pub raw: RawConfig,
    pub enabled: bool,
    pub disabled_by: Option<String>,
    pub global_source: Option<PathBuf>,
    include: Option<GlobSet>,
    exclude: GlobSet,
    protected: GlobSet,
    self_protected: GlobSet,
    pub pragmas: Vec<Pragma>,
    pub allow_patterns: Vec<Regex>,
    pub source: Option<PathBuf>,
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

impl Config {
    pub fn from_raw(root: PathBuf, raw: RawConfig, source: Option<PathBuf>) -> Result<Config> {
        let include = if raw.include.is_empty() {
            None
        } else {
            Some(build_globs(&raw.include)?)
        };
        let mut excl = raw.exclude.clone();
        excl.push(raw.ledger.clone());
        let exclude = build_globs(&excl)?;
        let protected = build_globs(&raw.protected_paths)?;
        let mut sp = self_protected();
        sp.push(raw.ledger.clone());
        let self_protected = build_globs(&sp)?;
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
        let enabled = raw.enabled;
        let disabled_by = if enabled {
            None
        } else {
            Some("enabled = false".into())
        };
        Ok(Config {
            root,
            raw,
            enabled,
            disabled_by,
            global_source: None,
            include,
            exclude,
            protected,
            self_protected,
            pragmas,
            allow_patterns,
            source,
        })
    }

    pub fn load(root: &Path) -> Result<Config> {
        let mut raw = RawConfig::default();
        let global = global_config_path().filter(|p| p.is_file());
        if let Some(g) = &global {
            raw.apply(parse_partial(g)?);
        }
        let out_of_scope = repo_in_scope(root, &raw.only_repos, &raw.skip_repos)?;
        let path = root.join(CONFIG_FILE);
        let (repo, source) = if path.is_file() {
            (Some(parse_partial(&path)?), Some(path))
        } else {
            (None, None)
        };
        let repo_enabled = repo.as_ref().and_then(|r| r.enabled);
        if let Some(r) = repo {
            raw.apply(r);
        }
        let mut cfg = Config::from_raw(root.to_path_buf(), raw, source)?;
        cfg.global_source = global;
        match (repo_enabled, out_of_scope) {
            (Some(true), _) => {
                cfg.enabled = true;
                cfg.disabled_by = None;
            }
            (Some(false), _) => cfg.disabled_by = Some(format!("enabled = false in {CONFIG_FILE}")),
            (None, _) if !cfg.enabled => {
                cfg.disabled_by = Some("enabled = false in the global config".into());
            }
            (None, Some(why)) => {
                cfg.enabled = false;
                cfg.disabled_by = Some(why);
            }
            (None, None) => {}
        }
        Ok(cfg)
    }

    pub fn rel(&self, path: &Path) -> PathBuf {
        path.strip_prefix(&self.root)
            .map_or_else(|_| path.to_path_buf(), Path::to_path_buf)
    }

    pub fn is_checked(&self, rel: &Path) -> bool {
        if self.exclude.is_match(rel) {
            return false;
        }
        match &self.include {
            Some(inc) => inc.is_match(rel),
            None => true,
        }
    }

    pub fn is_protected(&self, rel: &Path) -> bool {
        if self.enabled {
            self.protected.is_match(rel)
        } else {
            self.self_protected.is_match(rel)
        }
    }

    pub fn ledger_path(&self) -> PathBuf {
        self.root.join(&self.raw.ledger)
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

pub fn find_root_opt(start: &Path) -> Option<PathBuf> {
    let mut cur = Some(start);
    while let Some(d) = cur {
        if d.is_dir() && (d.join(CONFIG_FILE).is_file() || d.join(".git").exists()) {
            return Some(d.to_path_buf());
        }
        cur = d.parent();
    }
    None
}

pub fn find_root(start: &Path) -> PathBuf {
    let start = if start.is_file() {
        start.parent().unwrap_or(start)
    } else {
        start
    };
    find_root_opt(start).unwrap_or_else(|| start.to_path_buf())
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

fn repo_globs(pats: &[String]) -> Result<GlobSet> {
    let mut b = GlobSetBuilder::new();
    for p in pats {
        let e = expand_tilde(p).to_string_lossy().replace('\\', "/");
        let e = e.trim_end_matches('/').to_owned();
        b.add(Glob::new(&e).with_context(|| format!("invalid repo glob: {p}"))?);
        if !e.ends_with("**") {
            b.add(Glob::new(&format!("{e}/**"))?);
        }
    }
    Ok(b.build()?)
}

fn repo_in_scope(root: &Path, only: &[String], skip: &[String]) -> Result<Option<String>> {
    if only.is_empty() && skip.is_empty() {
        return Ok(None);
    }
    let root_c = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let candidates = [root.to_path_buf(), root_c];
    let hit = |pats: &[String]| -> Result<bool> {
        let gs = repo_globs(pats)?;
        Ok(candidates.iter().any(|c| gs.is_match(c)))
    };
    if !only.is_empty() && !hit(only)? {
        return Ok(Some(
            "this repository is not listed in only_repos of the global config".into(),
        ));
    }
    if !skip.is_empty() && hit(skip)? {
        return Ok(Some(
            "this repository is listed in skip_repos of the global config".into(),
        ));
    }
    Ok(None)
}
