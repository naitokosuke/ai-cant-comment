use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Lang {
    Bash,
    C,
    CSharp,
    Cpp,
    Css,
    Go,
    Hcl,
    Html,
    Java,
    JavaScript,
    Kotlin,
    Lua,
    Php,
    Python,
    Ruby,
    Rust,
    Scala,
    Swift,
    Toml,
    TypeScript,
    Tsx,
    Yaml,
}

pub const ALL: &[Lang] = &[
    Lang::Bash,
    Lang::C,
    Lang::CSharp,
    Lang::Cpp,
    Lang::Css,
    Lang::Go,
    Lang::Hcl,
    Lang::Html,
    Lang::Java,
    Lang::JavaScript,
    Lang::Kotlin,
    Lang::Lua,
    Lang::Php,
    Lang::Python,
    Lang::Ruby,
    Lang::Rust,
    Lang::Scala,
    Lang::Swift,
    Lang::Toml,
    Lang::TypeScript,
    Lang::Tsx,
    Lang::Yaml,
];

impl Lang {
    pub fn name(self) -> &'static str {
        match self {
            Lang::Bash => "bash",
            Lang::C => "c",
            Lang::CSharp => "csharp",
            Lang::Cpp => "cpp",
            Lang::Css => "css",
            Lang::Go => "go",
            Lang::Hcl => "hcl",
            Lang::Html => "html",
            Lang::Java => "java",
            Lang::JavaScript => "javascript",
            Lang::Kotlin => "kotlin",
            Lang::Lua => "lua",
            Lang::Php => "php",
            Lang::Python => "python",
            Lang::Ruby => "ruby",
            Lang::Rust => "rust",
            Lang::Scala => "scala",
            Lang::Swift => "swift",
            Lang::Toml => "toml",
            Lang::TypeScript => "typescript",
            Lang::Tsx => "tsx",
            Lang::Yaml => "yaml",
        }
    }

    pub fn extensions(self) -> &'static [&'static str] {
        match self {
            Lang::Bash => &["sh", "bash", "zsh", "ksh", "bats"],
            Lang::C => &["c", "h"],
            Lang::CSharp => &["cs", "csx"],
            Lang::Cpp => &[
                "cc", "cpp", "cxx", "c++", "hpp", "hh", "hxx", "h++", "ipp", "inl", "cu", "cuh",
            ],
            Lang::Css => &["css"],
            Lang::Go => &["go"],
            Lang::Hcl => &["tf", "tfvars", "hcl"],
            Lang::Html => &["html", "htm", "xhtml"],
            Lang::Java => &["java"],
            Lang::JavaScript => &["js", "mjs", "cjs", "jsx"],
            Lang::Kotlin => &["kt", "kts"],
            Lang::Lua => &["lua"],
            Lang::Php => &["php", "phtml"],
            Lang::Python => &["py", "pyi", "pyw"],
            Lang::Ruby => &["rb", "rake", "gemspec", "ru"],
            Lang::Rust => &["rs"],
            Lang::Scala => &["scala", "sc", "sbt"],
            Lang::Swift => &["swift"],
            Lang::Toml => &["toml"],
            Lang::TypeScript => &["ts", "mts", "cts"],
            Lang::Tsx => &["tsx"],
            Lang::Yaml => &["yml", "yaml"],
        }
    }

    pub fn from_name(name: &str) -> Option<Lang> {
        let n = name.to_ascii_lowercase();
        let alias = match n.as_str() {
            "sh" | "shell" | "zsh" => "bash",
            "c#" | "cs" | "c-sharp" => "csharp",
            "c++" | "cxx" => "cpp",
            "js" | "jsx" => "javascript",
            "ts" => "typescript",
            "py" => "python",
            "rb" => "ruby",
            "rs" => "rust",
            "kt" => "kotlin",
            "yml" => "yaml",
            "terraform" | "tf" => "hcl",
            other => other,
        };
        ALL.iter().copied().find(|l| l.name() == alias)
    }

    pub fn from_extension(ext: &str) -> Option<Lang> {
        let e = ext.to_ascii_lowercase();
        ALL.iter()
            .copied()
            .find(|l| l.extensions().contains(&e.as_str()))
    }

    pub fn detect(
        path: &Path,
        content: Option<&str>,
        overrides: &std::collections::BTreeMap<String, String>,
    ) -> Option<Lang> {
        let file_name = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
        if let Some(l) = overrides.get(file_name).and_then(|n| Lang::from_name(n)) {
            return Some(l);
        }
        if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            if let Some(l) = overrides.get(ext).and_then(|n| Lang::from_name(n)) {
                return Some(l);
            }
            if let Some(l) = Lang::from_extension(ext) {
                return Some(l);
            }
            return None;
        }
        match file_name {
            "Rakefile" | "Gemfile" | "Guardfile" | "Vagrantfile" | "Podfile" | "Brewfile" => {
                return Some(Lang::Ruby)
            }
            ".bashrc" | ".bash_profile" | ".zshrc" | ".profile" => return Some(Lang::Bash),
            _ => {}
        }
        let first = content?.lines().next()?;
        if !first.starts_with("#!") {
            return None;
        }
        let interp = first.trim_start_matches("#!").trim();
        let mut parts = interp.split_whitespace();
        let mut prog = parts.next().unwrap_or("");
        if prog.ends_with("/env") {
            prog = parts.find(|p| !p.starts_with('-')).unwrap_or("");
        }
        let base = prog.rsplit('/').next().unwrap_or(prog);
        if base.starts_with("python") {
            Some(Lang::Python)
        } else if matches!(base, "sh" | "bash" | "zsh" | "ksh" | "dash") {
            Some(Lang::Bash)
        } else if base.starts_with("node") || base == "deno" || base == "bun" {
            Some(Lang::JavaScript)
        } else if base.starts_with("ruby") {
            Some(Lang::Ruby)
        } else if base.starts_with("php") {
            Some(Lang::Php)
        } else if base.starts_with("lua") {
            Some(Lang::Lua)
        } else {
            None
        }
    }
}
