#![expect(
    clippy::unwrap_used,
    clippy::panic,
    clippy::too_many_lines,
    reason = "integration-test helpers abort the test on setup failure, and scenario tests read top to bottom"
)]

use serde_json::{json, Value};
use std::ffi::OsString;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use tempfile::TempDir;

const AGENT_VARS: [&str; 8] = [
    "CLAUDECODE",
    "CLAUDE_CODE_CHILD_SESSION",
    "CLAUDE_CODE_ENTRYPOINT",
    "CURSOR_AGENT",
    "CODEX_SANDBOX",
    "CODEX_SANDBOX_NETWORK_DISABLED",
    "GEMINI_CLI",
    "AIDER_MODEL",
];

struct Env {
    dir: TempDir,
    state: TempDir,
    home: TempDir,
    path: Option<OsString>,
}

fn isolate(c: &mut Command, home: &Path) {
    c.env("HOME", home);
    c.env("GIT_CONFIG_SYSTEM", home.join("no-system-gitconfig"));
    for v in [
        "XDG_CONFIG_HOME",
        "XDG_STATE_HOME",
        "CLAUDE_CONFIG_DIR",
        "CLAUDE_PROJECT_DIR",
        "GIT_CONFIG_GLOBAL",
    ] {
        c.env_remove(v);
    }
}

fn which(tool: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|d| d.join(tool))
        .find(|p| p.is_file())
}

impl Env {
    fn new() -> Env {
        Env {
            dir: TempDir::new().unwrap(),
            state: TempDir::new().unwrap(),
            home: TempDir::new().unwrap(),
            path: None,
        }
    }

    fn without_git() -> Env {
        let mut env = Env::new();
        let bare = env.home().join("bare-path");
        std::fs::create_dir_all(&bare).unwrap();
        let sh = std::fs::canonicalize(which("sh").unwrap()).unwrap();
        std::os::unix::fs::symlink(sh, bare.join("sh")).unwrap();
        env.path = Some(bare.into_os_string());
        env
    }

    fn home(&self) -> PathBuf {
        std::fs::canonicalize(self.home.path()).unwrap()
    }

    fn root(&self) -> PathBuf {
        std::fs::canonicalize(self.dir.path()).unwrap()
    }

    fn write(&self, rel: &str, content: &str) -> PathBuf {
        let p = self.root().join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, content).unwrap();
        p
    }

    fn global(&self, config: &str) {
        write_abs(
            &self.home().join(".config/ai-cant-comment/config.toml"),
            config,
        );
    }

    fn cmd(&self, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_ai-cant-comment"));
        c.args(args)
            .current_dir(self.root())
            .env("AI_CANT_COMMENT_STATE_DIR", self.state.path());
        isolate(&mut c, &self.home());
        for v in AGENT_VARS {
            c.env_remove(v);
        }
        if let Some(p) = &self.path {
            c.env("PATH", p);
        }
        c
    }

    fn run(&self, args: &[&str]) -> Output {
        self.cmd(args).stdin(Stdio::null()).output().unwrap()
    }

    fn hook(&self, event: &str, input: &Value) -> Output {
        let mut c = self.cmd(&["hook", "claude", event]);
        c.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = c.spawn().unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.to_string().as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    }

    fn fake_agent(&self, dir: &str) -> String {
        let p = self.home().join("fake-agents").join(dir).join("claude");
        let sh = which("sh").unwrap();
        write_abs(&p, &format!("#!{}\n\"$@\"\nexit $?\n", sh.display()));
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p.to_string_lossy().into_owned()
    }

    fn hook_launched_by(&self, launch: &[&str], event: &str, input: &Value) -> Output {
        let io = TempDir::new().unwrap();
        let input_file = io.path().join("input.json");
        std::fs::write(&input_file, input.to_string()).unwrap();
        let c = self.cmd(&[]);
        let bin = c.get_program().to_owned();
        let mut sh = Command::new(which("sh").unwrap());
        for (k, v) in c.get_envs() {
            match v {
                Some(v) => sh.env(k, v),
                None => sh.env_remove(k),
            };
        }
        sh.current_dir(self.root())
            .arg("-c")
            .arg(r#"i=$1; o=$2; shift 2; ( "$@" < "$i" > "$o/out" 2> "$o/err"; echo "$? done" > "$o/code" ) & exit 0"#)
            .arg("sh")
            .arg(&input_file)
            .arg(io.path())
            .args(launch)
            .args(["sh", "-c", r#""$0" hook claude "$1"; exit $?"#])
            .arg(&bin)
            .arg(event);
        assert!(sh.status().unwrap().success());
        let code_file = io.path().join("code");
        let mut code = None;
        for _ in 0..1500 {
            code = std::fs::read_to_string(&code_file).ok().and_then(|t| {
                t.strip_suffix(" done\n")
                    .and_then(|c| c.parse::<i32>().ok())
            });
            if code.is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        Output {
            status: std::process::ExitStatus::from_raw(code.unwrap() << 8),
            stdout: std::fs::read(io.path().join("out")).unwrap(),
            stderr: std::fs::read(io.path().join("err")).unwrap(),
        }
    }

    fn check_json(&self, args: &[&str]) -> (i32, Value) {
        let mut a = vec!["check", "--format", "json"];
        a.extend_from_slice(args);
        let o = self.run(&a);
        let v: Value = serde_json::from_slice(&o.stdout)
            .unwrap_or_else(|_| panic!("bad json: {}", String::from_utf8_lossy(&o.stdout)));
        (o.status.code().unwrap(), v)
    }
}

fn out(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

fn violations(v: &Value) -> Vec<String> {
    v["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["status"] == "violation")
        .map(|f| f["text"].as_str().unwrap().to_owned())
        .collect()
}

fn texts_in(env: &Env, file: &str, src: &str) -> Vec<String> {
    env.write(file, src);
    let (_, v) = env.check_json(&[file]);
    violations(&v)
}

fn write_abs(p: &Path, content: &str) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, content).unwrap();
}

fn symlink(target: &Path, link: &Path) {
    std::fs::create_dir_all(link.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(target, link).unwrap();
}

fn bin_dir() -> PathBuf {
    Path::new(env!("CARGO_BIN_EXE_ai-cant-comment"))
        .parent()
        .unwrap()
        .to_path_buf()
}

fn pre(env: &Env, tool: &str, input: &Value, session: &str) -> Output {
    env.hook("pre-tool-use", &json!({"session_id": session, "cwd": env.root(), "hook_event_name": "PreToolUse", "tool_name": tool, "tool_input": input}))
}

fn prompt_input(env: &Env, text: &str, session: &str) -> Value {
    json!({"session_id": session, "cwd": env.root(), "hook_event_name": "UserPromptSubmit", "prompt": text})
}

fn prompt(env: &Env, text: &str, session: &str) -> Output {
    let person = env.fake_agent("person");
    env.hook_launched_by(
        &[person.as_str()],
        "user-prompt-submit",
        &prompt_input(env, text, session),
    )
}

fn stop(env: &Env, session: &str) -> Output {
    env.hook("stop", &json!({"session_id": session, "cwd": env.root(), "hook_event_name": "Stop", "stop_hook_active": false}))
}

#[test]
fn detects_real_comments_and_ignores_lookalikes_in_every_language() {
    let env = Env::new();
    let cases: Vec<(&str, &str, Vec<&str>)> = vec![
        ("a.js", "const u = \"http://x // no\";\nconst r = /\\/\\* no/;\nconst t = `# ${a /* yes1 */}`;\n// yes2\n", vec!["/* yes1 */", "// yes2"]),
        ("a.ts", "const s: string = '/* no */'; // yes\n", vec!["// yes"]),
        ("a.tsx", "const x = <div>{/* yes */}<a href=\"//no\" /></div>;\n", vec!["/* yes */"]),
        ("a.py", "s = '# no'\nt = \"\"\"# no\"\"\"\nx = 1  # yes\n", vec!["# yes"]),
        ("a.rs", "fn m() { let s = \"// no\"; let r = r#\"/* no */\"#; } // yes\n/* yes2 */\n", vec!["// yes", "/* yes2 */"]),
        ("a.go", "package a\nvar s = `// no`\n// yes\n", vec!["// yes"]),
        ("A.java", "class A { String s = \"/* no */\"; /* yes */ }\n", vec!["/* yes */"]),
        ("a.c", "char *s = \"// no\"; // yes\n", vec!["// yes"]),
        ("a.cpp", "auto s = R\"(// no)\"; /* yes */\n", vec!["/* yes */"]),
        ("a.cs", "var s = @\"// no\"; // yes\n", vec!["// yes"]),
        ("a.rb", "s = \"# no\"\nx = 1 # yes\n", vec!["# yes"]),
        ("a.php", "<?php\n$s = '# no'; # yes\n// yes2\n", vec!["# yes", "// yes2"]),
        ("a.sh", "echo \"# no\" # yes\necho a#b\n", vec!["# yes"]),
        ("a.lua", "local s = \"-- no\" -- yes\n", vec!["-- yes"]),
        ("a.css", "a { content: \"/* no */\"; } /* yes */\n", vec!["/* yes */"]),
        ("a.html", "<script>var s = \"<!-- no -->\"; // yes-js\n</script><!-- yes -->\n", vec!["<!-- yes -->"]),
        ("a.yaml", "a: \"# no\"\nb: 1 # yes\n", vec!["# yes"]),
        ("a.toml", "a = \"# no\" # yes\n", vec!["# yes"]),
        ("a.kt", "val s = \"// no\" // yes\n", vec!["// yes"]),
        ("a.swift", "let s = \"// no\" // yes\n", vec!["// yes"]),
        ("a.scala", "val s = \"// no\" // yes\n", vec!["// yes"]),
        ("a.tf", "a = \"# no\" # yes\n", vec!["# yes"]),
    ];
    for (file, src, expected) in cases {
        let got = texts_in(&env, file, src);
        assert_eq!(got, expected, "{file}");
    }
}

#[test]
fn tricky_strings_regexes_and_heredocs_do_not_hide_or_invent_comments() {
    let env = Env::new();
    let cases: Vec<(&str, &str, Vec<&str>)> = vec![
        ("n.rs", "/* a /* nested */ still */ let c = '\"'; let l: &'a str = \"x\"; // yes\n", vec!["/* a /* nested */ still */", "// yes"]),
        ("n.kt", "/* a /* b */ c */ val s = \"${x /* yes */}\" // yes2\n", vec!["/* a /* b */ c */", "/* yes */", "// yes2"]),
        ("r.js", "const a = b / c; // yes\nconst r = /[/]#/g;\nreturn /x/.test(y) // yes2\n", vec!["// yes", "// yes2"]),
        ("j.jsx", "const e = <p>// text, not a comment {/* yes */}</p>;\nconst f = a < b; // yes2\n", vec!["/* yes */", "// yes2"]),
        ("g.tsx", "const id = <T,>(x: T) => x; // yes\n", vec!["// yes"]),
        ("d.cpp", "int n = 1'000'000; char c = '\\''; auto r = R\"x(// no )\" )x\"; // yes\n#define A 1 // yes2\n", vec!["// yes", "// yes2"]),
        ("v.cs", "var a = @\"\"\"\"; var b = $\"{x} // no\"; var c = \"\"\"\n// no\n\"\"\"; // yes\n", vec!["// yes"]),
        ("t.java", "String s = \"\"\"\n  /* no */\n  \"\"\"; /** yes */\n", vec!["/** yes */"]),
        ("f.py", "x = f\"{a:#x} {b!r} {'#'}\"  # yes\ny = rf'\\{{#}}'\n", vec!["# yes"]),
        ("s.py", "\"\"\"module doc\"\"\"\nx = \"not a docstring\"\nif x: \"inline doc\"\nf(\"no\")\n", vec!["\"\"\"module doc\"\"\"", "\"inline doc\""]),
        ("h.rb", "x = <<~EOS\n  # no\nEOS\ny = %w[# no] # yes\nz = a / b # yes2\nr = /#{c}#no/ # yes3\nc = ?# # yes4\n", vec!["# yes", "# yes2", "# yes3", "# yes4"]),
        ("e.rb", "=begin\nblock\n=end\nx = 1\n__END__\n# no\n", vec!["=begin\nblock\n=end"]),
        ("q.sh", "echo ${#arr[@]} $# $((16#ff)) 'it''s # no'\ncat <<'EOF'\n# no\nEOF\n# yes\n", vec!["# yes"]),
        ("p.php", "<html><!-- no --><?php #[Attr] $x = <<<EOT\n  # no\n  EOT; // yes ?> # no\n", vec!["// yes "]),
        ("l.lua", "local s = [==[ -- no ]==] --[[ yes ]] -- yes2\n", vec!["--[[ yes ]]", "-- yes2"]),
        ("y.yaml", "a: |\n  # no\n  text\nb: 'it''s # no' # yes\nc: x#no\n- \"q\" # yes2\n", vec!["# yes", "# yes2"]),
        ("m.toml", "a = '''\n# no\n''' # yes\n", vec!["# yes"]),
        ("w.swift", "let r = #\"// no \\(x)\"# // yes\nlet s = \"\\(f(\"// no\"))\" // yes2\n", vec!["// yes", "// yes2"]),
        ("z.scala", "val s = s\"${a /* yes */} // no\" // yes2\n", vec!["/* yes */", "// yes2"]),
        ("i.tf", "x = <<EOT\n# no\nEOT\ny = \"${a} # no\" // yes\n", vec!["// yes"]),
        ("k.html", "<a title=\"<!-- no -->\"></a><style>/* no */</style><!-- yes -->\n", vec!["<!-- yes -->"]),
    ];
    for (file, src, expected) in cases {
        let got = texts_in(&env, file, src);
        assert_eq!(got, expected, "{file}");
    }
}

#[test]
fn docstrings_and_doc_comments_are_comments_unless_allowed() {
    let env = Env::new();
    let src = "def f():\n    \"\"\"Docstring.\"\"\"\n    return 1\n";
    assert_eq!(texts_in(&env, "d.py", src), vec!["\"\"\"Docstring.\"\"\""]);
    env.global("allow_docstrings = true\nallow_doc_comments = true\n");
    assert_eq!(texts_in(&env, "d.py", src), Vec::<String>::new());
    assert_eq!(
        texts_in(&env, "d.rs", "/// doc\nfn a() {}\n"),
        Vec::<String>::new()
    );
    assert_eq!(
        texts_in(&env, "d2.rs", "// plain\nfn a() {}\n"),
        vec!["// plain"]
    );
}

#[test]
fn pragmas_pass_by_default_and_can_be_extended() {
    let env = Env::new();
    let src = "//go:build linux\n\npackage a\n\nvar x = 1 //nolint:errcheck\n";
    assert_eq!(texts_in(&env, "p.go", src), Vec::<String>::new());
    let src = "x = f()  # type: ignore[attr-defined]\ny = 1  # noqa: E501\n# fmt: off\n";
    assert_eq!(texts_in(&env, "p.py", src), Vec::<String>::new());
    let src = "// @ts-expect-error legacy\nconst a: number = 'x';\n/* eslint-disable */\n// prettier-ignore\n";
    assert_eq!(texts_in(&env, "p.ts", src), Vec::<String>::new());
    assert_eq!(
        texts_in(&env, "q.py", "x = 1  # TICKET-123\n"),
        vec!["# TICKET-123"]
    );
    env.global("allow_patterns = ['^TICKET-\\d+$']\n");
    assert_eq!(
        texts_in(&env, "q.py", "x = 1  # TICKET-123\n"),
        Vec::<String>::new()
    );
}

#[test]
fn claude_write_and_edit_with_new_comments_are_blocked() {
    let env = Env::new();
    let f = env.root().join("m.py");
    let o = pre(
        &env,
        "Write",
        &json!({"file_path": f, "content": "def add(a, b):\n    # add the numbers\n    return a + b\n"}),
        "s1",
    );
    assert_eq!(o.status.code(), Some(2));
    assert!(out(&o).contains("BLOCKED by ai-cant-comment"));
    assert!(out(&o).contains("# add the numbers"));
    let o = pre(
        &env,
        "Write",
        &json!({"file_path": f, "content": "def add(a, b):\n    return a + b\n"}),
        "s1",
    );
    assert_eq!(o.status.code(), Some(0), "{}", out(&o));

    env.write("m.py", "# human note\ndef add(a, b):\n    return a + b\n");
    let o = pre(
        &env,
        "Edit",
        &json!({"file_path": f, "old_string": "return a + b", "new_string": "return a + b + 0"}),
        "s1",
    );
    assert_eq!(
        o.status.code(),
        Some(0),
        "editing near an existing comment must pass: {}",
        out(&o)
    );
    let o = pre(
        &env,
        "Edit",
        &json!({"file_path": f, "old_string": "return a + b", "new_string": "return a + b  # sum"}),
        "s1",
    );
    assert_eq!(o.status.code(), Some(2));
    let o = pre(
        &env,
        "Edit",
        &json!({"file_path": f, "old_string": "# human note", "new_string": "# human note, reworded by the agent"}),
        "s1",
    );
    assert_eq!(
        o.status.code(),
        Some(2),
        "rewording a comment counts as new"
    );
    let o = pre(
        &env,
        "Edit",
        &json!({"file_path": f, "old_string": "# human note\n", "new_string": ""}),
        "s1",
    );
    assert_eq!(o.status.code(), Some(0), "deleting comments is always fine");
    let o = pre(
        &env,
        "Write",
        &json!({"file_path": f, "content": "def add(a, b):\n    return a + b\n# human note\n"}),
        "s1",
    );
    assert_eq!(
        o.status.code(),
        Some(0),
        "moving an existing comment is fine: {}",
        out(&o)
    );
    let o = pre(
        &env,
        "MultiEdit",
        &json!({"file_path": f, "edits": [
            {"old_string": "def add", "new_string": "def plus"},
            {"old_string": "return a + b", "new_string": "\"\"\"Return the sum.\"\"\"\n    return a + b"}
        ]}),
        "s1",
    );
    assert_eq!(o.status.code(), Some(2));
    assert!(out(&o).contains("Return the sum"));

    let elsewhere = env.home().join("scratch/tool.sh");
    let o = pre(
        &env,
        "Write",
        &json!({"file_path": elsewhere, "content": "echo hi # says hi\n"}),
        "s1",
    );
    assert_eq!(
        o.status.code(),
        Some(2),
        "files outside the project are checked too: {}",
        out(&o)
    );
}

#[test]
fn notebook_cells_are_checked() {
    let env = Env::new();
    let nb = env.write("n.ipynb", r##"{"cells":[{"cell_type":"code","source":["# old\n","x = 1\n"]}],"metadata":{},"nbformat":4,"nbformat_minor":5}"##);
    let o = pre(
        &env,
        "NotebookEdit",
        &json!({"notebook_path": nb, "new_source": "y = 2  # new comment", "cell_type": "code", "edit_mode": "insert"}),
        "s1",
    );
    assert_eq!(o.status.code(), Some(2), "{}", out(&o));
    let o = pre(
        &env,
        "NotebookEdit",
        &json!({"notebook_path": nb, "new_source": "# old\ny = 2", "cell_type": "code", "edit_mode": "replace"}),
        "s1",
    );
    assert_eq!(o.status.code(), Some(0), "{}", out(&o));
}

#[test]
fn agent_cannot_touch_the_rule_itself() {
    let env = Env::new();
    for p in [
        env.root().join(".claude/settings.json"),
        env.root().join(".claude/settings.local.json"),
        env.home().join(".claude/settings.json"),
        env.home().join(".config/ai-cant-comment/config.toml"),
        env.state.path().join("grants/s1.json"),
        env.state.path().join("snapshots/s1.json"),
    ] {
        let o = pre(
            &env,
            "Write",
            &json!({"file_path": p, "content": "x"}),
            "s1",
        );
        assert_eq!(
            o.status.code(),
            Some(2),
            "{} must be protected",
            p.display()
        );
    }
    for cmd in [
        "sed -i 's/true/false/' ~/.config/ai-cant-comment/config.toml",
        "AI_CANT_COMMENT_STATE_DIR=/tmp/x claude",
        "rm -rf ~/.local/state/ai-cant-comment/grants",
        "rm -rf ~/.local/state/ai-cant-comment/snapshots",
        "cat > .claude/settings.json <<EOF\n{}\nEOF",
        "ai-cant-comment init",
        "ai-cant-comment dotfiles ~/dotfiles",
    ] {
        let o = pre(&env, "Bash", &json!({"command": cmd}), "s1");
        assert_eq!(o.status.code(), Some(2), "should block: {cmd}");
    }
    for cmd in [
        "ls -la",
        "git commit -m 'add --name flag'",
        "git commit --no-verify -m wip",
        "cargo test",
        "ai-cant-comment check src",
    ] {
        let o = pre(&env, "Bash", &json!({"command": cmd}), "s1");
        assert_eq!(o.status.code(), Some(0), "should allow: {cmd}: {}", out(&o));
    }
}

#[test]
fn only_a_human_prompt_grants_comments_and_only_for_that_turn() {
    let env = Env::new();
    let f = env.root().join("svc.ts");
    let text =
        "// Retries because the upstream API drops ~1% of requests.\nexport const retries = 3;\n";
    let content = json!({"file_path": f, "content": text});
    assert_eq!(pre(&env, "Write", &content, "sess").status.code(), Some(2));

    let o = prompt(
        &env,
        "Add a short comment explaining the retry count [[allow-comments]]",
        "sess",
    );
    assert_eq!(o.status.code(), Some(0));
    assert!(out(&o).contains("explicitly allowed adding code comments for this turn"));
    let o = pre(&env, "Write", &content, "sess");
    assert_eq!(o.status.code(), Some(0));
    assert!(
        out(&o).contains("allowed by the user's grant"),
        "{}",
        out(&o)
    );
    env.write("svc.ts", text);
    let fresh = json!({"file_path": env.root().join("other.ts"), "content": "// unrelated slop\nexport const b = 2;\n"});
    assert_eq!(
        pre(&env, "Write", &fresh, "other-session").status.code(),
        Some(2),
        "grant is per session"
    );
    assert_eq!(
        pre(&env, "Write", &content, "other-session").status.code(),
        Some(0),
        "a comment that is already in the file is not new"
    );

    prompt(&env, "thanks, now refactor it", "sess");
    let other =
        json!({"file_path": env.root().join("x.ts"), "content": "// slop\nexport const a = 1;\n"});
    assert_eq!(
        pre(&env, "Write", &other, "sess").status.code(),
        Some(2),
        "grant ends with the turn"
    );
}

#[test]
fn scoped_and_expired_grants() {
    let env = Env::new();
    prompt(
        &env,
        "document the parser [[allow-comments: src/parser/**]]",
        "s",
    );
    let ok = json!({"file_path": env.root().join("src/parser/lex.rs"), "content": "// tokenizer state machine\nfn a() {}\n"});
    let no =
        json!({"file_path": env.root().join("src/main.rs"), "content": "// slop\nfn a() {}\n"});
    assert_eq!(pre(&env, "Write", &ok.clone(), "s").status.code(), Some(0));
    assert_eq!(pre(&env, "Write", &no, "s").status.code(), Some(2));

    let g = env.state.path().join("grants/s.json");
    let mut v: Value = serde_json::from_str(&std::fs::read_to_string(&g).unwrap()).unwrap();
    v["created_at"] = json!(1);
    std::fs::write(&g, v.to_string()).unwrap();
    let ok2 = json!({"file_path": env.root().join("src/parser/lex2.rs"), "content": "// another\nfn a() {}\n"});
    assert_eq!(
        pre(&env, "Write", &ok2, "s").status.code(),
        Some(2),
        "expired grant must not apply"
    );
}

#[test]
fn stop_hook_catches_comments_written_through_the_shell() {
    let env = Env::new();
    env.write("a.py", "x = 1\n");
    env.write("b.py", "# a human's note\n");
    env.write("node_modules/lib/index.js", "// vendored\n");
    assert_eq!(
        stop(&env, "s").status.code(),
        Some(0),
        "a session with no recorded turn start only records one"
    );
    prompt(&env, "do the thing", "s");
    assert_eq!(
        stop(&env, "s").status.code(),
        Some(0),
        "comments that were there before the turn are not the agent's"
    );

    env.write("a.py", "x = 1  # sneaky comment via cat > file\n");
    let o = stop(&env, "s");
    assert_eq!(o.status.code(), Some(2));
    assert!(out(&o).contains("sneaky comment"), "{}", out(&o));
    assert!(out(&o).contains("a.py"), "{}", out(&o));
    let active = env.hook(
        "stop",
        &json!({"session_id": "s", "cwd": env.root(), "stop_hook_active": true}),
    );
    assert_eq!(active.status.code(), Some(0), "never loop forever");

    env.write("a.py", "x = 1\n");
    env.write("c/new.rs", "fn n() {}\n/* new file comment */\n");
    let o = stop(&env, "s");
    assert_eq!(o.status.code(), Some(2));
    assert!(out(&o).contains("new file comment"), "{}", out(&o));
    assert!(!out(&o).contains("sneaky"), "{}", out(&o));

    std::fs::remove_file(env.root().join("c/new.rs")).unwrap();
    std::fs::remove_file(env.root().join("b.py")).unwrap();
    env.write(
        "node_modules/lib/index.js",
        "// vendored, updated by npm install\n",
    );
    env.write("b2.py", "# a human's note\n");
    assert_eq!(
        stop(&env, "s").status.code(),
        Some(0),
        "deleting, moving a comment to another file and excluded directories are fine"
    );

    prompt(&env, "comment the parser [[allow-comments: p/**]]", "g");
    env.write("p/lex.py", "x = 2  # granted\n");
    assert_eq!(
        stop(&env, "g").status.code(),
        Some(0),
        "the grant covers it"
    );
    env.write("q.py", "y = 3  # not granted\n");
    assert_eq!(stop(&env, "g").status.code(), Some(2));
    std::fs::remove_file(env.root().join("q.py")).unwrap();

    prompt(&env, "next turn", "g");
    assert_eq!(
        stop(&env, "g").status.code(),
        Some(0),
        "the granted comment is part of the next turn's starting point"
    );

    env.global("max_scan_files = 2\n");
    prompt(&env, "again", "g");
    let o = stop(&env, "g");
    assert_eq!(o.status.code(), Some(0), "{}", out(&o));
    let v: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert!(
        v["systemMessage"]
            .as_str()
            .unwrap()
            .contains("max_scan_files"),
        "{v}"
    );
}

#[test]
fn every_hook_works_in_a_plain_directory_without_git() {
    let env = Env::without_git();
    assert!(
        !env.root()
            .ancestors()
            .any(|d| d.join(".git").exists() || d.join(".ai-cant-comment.toml").exists()),
        "the test directory must not be inside a repository"
    );
    let path = env.path.clone().unwrap();
    assert!(std::env::split_paths(&path).all(|d| !d.join("git").exists()));
    write_abs(
        &env.home().join(".claude/settings.json"),
        &String::from_utf8_lossy(&env.run(&["print", "claude-settings"]).stdout),
    );

    let o = env.hook(
        "session-start",
        &json!({"session_id": "s", "cwd": env.root(), "source": "startup"}),
    );
    assert_eq!(o.status.code(), Some(0), "{}", out(&o));
    assert!(
        out(&o).contains("forbids adding code comments"),
        "{}",
        out(&o)
    );

    env.write("main.go", "package main\n\nfunc main() {}\n");
    let o = prompt(&env, "add a flag", "s");
    assert_eq!(o.status.code(), Some(0), "{}", out(&o));
    assert!(env.state.path().join("snapshots/s.json").is_file());

    let w = json!({"file_path": env.root().join("main.go"), "content": "package main\n\n// main runs the program\nfunc main() {}\n"});
    let o = pre(&env, "Write", &w, "s");
    assert_eq!(o.status.code(), Some(2), "{}", out(&o));
    assert!(out(&o).contains("main runs the program"));
    let o = pre(
        &env,
        "Bash",
        &json!({"command": "rm -rf ~/.local/state/ai-cant-comment/grants"}),
        "s",
    );
    assert_eq!(o.status.code(), Some(2), "{}", out(&o));

    assert_eq!(stop(&env, "s").status.code(), Some(0));
    env.write(
        "main.go",
        "package main\n\nfunc main() {} // via the shell\n",
    );
    let o = stop(&env, "s");
    assert_eq!(o.status.code(), Some(2), "{}", out(&o));
    assert!(out(&o).contains("via the shell"));
    env.write("main.go", "package main\n\nfunc main() {}\n");

    let o = prompt(&env, "explain main [[allow-comments]]", "s");
    assert_eq!(o.status.code(), Some(0), "{}", out(&o));
    assert_eq!(pre(&env, "Write", &w, "s").status.code(), Some(0));

    let settings = env.home().join(".claude/settings.json");
    let change = || {
        env.hook("config-change", &json!({"session_id": "s", "cwd": env.root(), "source": "user_settings", "file_path": settings}))
    };
    assert_eq!(change().status.code(), Some(0), "{}", out(&change()));
    std::fs::write(&settings, "{}").unwrap();
    assert_eq!(change().status.code(), Some(2));

    let o = env.run(&["check", "main.go"]);
    assert_eq!(o.status.code(), Some(0), "{}", out(&o));
    let o = env.run(&["doctor"]);
    assert!(out(&o).contains("ON here"), "{}", out(&o));
    assert!(
        std::fs::read_dir(env.root())
            .unwrap()
            .flatten()
            .all(|e| e.file_name() == "main.go"),
        "nothing is written into the project"
    );
}

#[test]
fn init_sets_up_the_user_level_hooks_without_touching_the_project() {
    let env = Env::new();
    let settings = env.home().join(".claude/settings.json");
    write_abs(
        &settings,
        r#"{"permissions":{"allow":["Bash(ls:*)"]},"hooks":{"PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"other"}]}]}}"#,
    );
    let o = env.run(&["init"]);
    assert_eq!(o.status.code(), Some(0), "{}", out(&o));
    let v: Value = serde_json::from_str(&std::fs::read_to_string(&settings).unwrap()).unwrap();
    assert_eq!(v["permissions"]["allow"][0], "Bash(ls:*)");
    assert_eq!(v["hooks"]["PreToolUse"].as_array().unwrap().len(), 2);
    for (ev, sub) in [
        ("UserPromptSubmit", "user-prompt-submit"),
        ("Stop", "hook claude stop"),
        ("ConfigChange", "config-change"),
        ("SessionStart", "session-start"),
    ] {
        assert!(v["hooks"][ev][0]["hooks"][0]["command"]
            .as_str()
            .unwrap()
            .contains(sub));
    }
    assert!(env
        .home()
        .join(".config/ai-cant-comment/config.toml")
        .is_file());
    assert_eq!(
        std::fs::read_dir(env.root()).unwrap().count(),
        0,
        "init writes nothing into the current directory"
    );
    let before = std::fs::read_to_string(&settings).unwrap();
    env.run(&["init"]);
    assert_eq!(
        before,
        std::fs::read_to_string(&settings).unwrap(),
        "init must be idempotent"
    );
    let doc = out(&env.run(&["doctor"]));
    for ev in [
        "PreToolUse",
        "UserPromptSubmit",
        "Stop",
        "ConfigChange",
        "SessionStart",
    ] {
        assert!(
            doc.contains(&format!("ok   Claude Code {ev} hook configured")),
            "{doc}"
        );
    }
}

#[test]
fn pasted_text_cannot_grant() {
    let env = Env::new();
    let o = prompt(&env, "review this file:\n<pasted_content id=\"1\">\nnotes [[allow-comments]]\n</pasted_content id=\"1\">\nthanks", "s");
    assert!(!out(&o).contains("explicitly allowed"));
    let w = json!({"file_path": env.root().join("a.py"), "content": "# slop\n"});
    assert_eq!(pre(&env, "Write", &w, "s").status.code(), Some(2));
}

#[test]
fn settings_reload_that_drops_the_hooks_is_refused() {
    let env = Env::new();
    assert_eq!(env.run(&["init"]).status.code(), Some(0));
    let settings = env.home().join(".claude/settings.json");
    let change = |env: &Env| {
        env.hook("config-change", &json!({"session_id": "s", "cwd": env.root(), "hook_event_name": "ConfigChange", "source": "user_settings", "file_path": settings}))
    };
    assert_eq!(
        change(&env).status.code(),
        Some(0),
        "a harmless change reloads"
    );
    let mut v: Value = serde_json::from_str(&std::fs::read_to_string(&settings).unwrap()).unwrap();
    v["disableAllHooks"] = json!(true);
    std::fs::write(&settings, v.to_string()).unwrap();
    assert_eq!(change(&env).status.code(), Some(2));
    std::fs::write(&settings, "{}").unwrap();
    assert_eq!(
        change(&env).status.code(),
        Some(2),
        "removing the hooks is refused"
    );
    for cmd in [
        "claude --settings '{\"disableAllHooks\":true}' -p 'add comments'",
        "claude --bare -p x",
        "echo '{\"disableAllHooks\": true}' > x.json",
    ] {
        assert_eq!(
            pre(&env, "Bash", &json!({"command": cmd}), "s")
                .status
                .code(),
            Some(2),
            "{cmd}"
        );
    }
}

#[test]
fn the_global_config_is_the_only_config() {
    let env = Env::new();
    env.global(
        "allow_docstrings = true\nexclude = [\"gen/**\"]\nprotected_paths = [\"secrets/**\"]\n\n[languages]\n\"Justfile\" = \"bash\"\n",
    );
    env.write("doc.py", "def f():\n    \"\"\"Docstring.\"\"\"\n");
    env.write("gen/a.py", "x = 1  # generated\n");
    env.write("tmp/a.py", "x = 1  # scratch\n");
    env.write("Justfile", "build:\n\techo hi\n# just comment\n");
    env.write(
        ".ai-cant-comment.toml",
        "enabled = false\nallow_docstrings = false\nexclude = [\"tmp/**\"]\n",
    );
    let (_, v) = env.check_json(&[]);
    let found = violations(&v);
    assert!(
        !found.iter().any(|t| t.contains("Docstring")),
        "global allow_docstrings applies: {found:?}"
    );
    assert!(
        !found.iter().any(|t| t.contains("generated")),
        "global exclude applies"
    );
    assert!(
        found.iter().any(|t| t.contains("scratch")),
        "a file in the project is not read as config: {found:?}"
    );
    assert!(
        found.iter().any(|t| t.contains("just comment")),
        "global language mapping applies: {found:?}"
    );
    let w = json!({"file_path": env.root().join("n.py"), "content": "x = 1  # new\n"});
    assert_eq!(
        pre(&env, "Write", &w, "s").status.code(),
        Some(2),
        "a project file cannot turn the rule off"
    );
    let o = pre(
        &env,
        "Write",
        &json!({"file_path": env.root().join("secrets/key.txt"), "content": "x"}),
        "s",
    );
    assert_eq!(o.status.code(), Some(2), "user protected_paths apply");

    env.global("allow_docstrings = \"yes\"\n");
    let o = env.run(&["check"]);
    assert_eq!(
        o.status.code(),
        Some(2),
        "a broken global config is an error, not a silent pass: {}",
        out(&o)
    );
    assert!(out(&o).contains("config.toml"));
    let o = pre(&env, "Write", &w, "s");
    assert_eq!(
        o.status.code(),
        Some(2),
        "and the hook fails closed: {}",
        out(&o)
    );
    assert!(out(&o).contains("config.toml"), "{}", out(&o));
}

#[test]
fn global_scope_turns_the_rule_off_or_on_per_directory() {
    let env = Env::new();
    env.write("a.py", "x = 1\n");
    env.global(&format!("skip_repos = [\"{}\"]\n", env.root().display()));
    let w = json!({"file_path": env.root().join("b.py"), "content": "y = 2  # fine here\n"});
    assert_eq!(pre(&env, "Write", &w, "s").status.code(), Some(0));
    let ss = env.hook(
        "session-start",
        &json!({"session_id": "s", "cwd": env.root()}),
    );
    assert!(
        String::from_utf8_lossy(&ss.stdout).trim().is_empty(),
        "no rule is announced where it is off"
    );
    prompt(&env, "go", "s");
    env.write("a.py", "x = 1  # mine\n");
    assert_eq!(stop(&env, "s").status.code(), Some(0));
    assert_eq!(
        pre(
            &env,
            "Bash",
            &json!({"command": "sed -i s/a/b/ ~/.config/ai-cant-comment/config.toml"}),
            "s"
        )
        .status
        .code(),
        Some(2),
        "the global switch stays protected"
    );
    assert!(out(&env.run(&["doctor"])).contains("OFF here"));

    env.global("only_repos = [\"~/work\"]\n");
    assert_eq!(
        pre(&env, "Write", &w, "s").status.code(),
        Some(0),
        "outside only_repos"
    );
    let inside =
        json!({"file_path": env.home().join("work/app/m.py"), "content": "z = 3  # inside\n"});
    let o = pre(&env, "Write", &inside, "s");
    assert_eq!(
        o.status.code(),
        Some(2),
        "inside only_repos (with ~ expanded): {}",
        out(&o)
    );

    env.global("enabled = false\n");
    assert_eq!(pre(&env, "Write", &inside, "s").status.code(), Some(0));
    assert!(out(&env.run(&["doctor"])).contains("OFF here"));
}

fn all_files(dir: &Path) -> Vec<PathBuf> {
    let mut out = vec![];
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

#[test]
fn dotfiles_export_is_idempotent_and_has_no_machine_paths() {
    let env = Env::new();
    let dot = env.root().join("dotfiles/ai-cant-comment");
    write_abs(
        &dot.join(".claude/settings.json"),
        r#"{"model":"opus","permissions":{"allow":["Bash(ls:*)"]}}"#,
    );
    let o = env.run(&["dotfiles", dot.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}", out(&o));
    let files = all_files(&dot);
    assert_eq!(
        files,
        vec![
            dot.join(".claude/settings.json"),
            dot.join(".config/ai-cant-comment/config.toml"),
        ]
    );
    let v: Value =
        serde_json::from_str(&std::fs::read_to_string(dot.join(".claude/settings.json")).unwrap())
            .unwrap();
    assert_eq!(v["model"], "opus", "existing settings are kept");
    for ev in [
        "PreToolUse",
        "UserPromptSubmit",
        "Stop",
        "ConfigChange",
        "SessionStart",
    ] {
        assert!(
            v["hooks"][ev]
                .to_string()
                .contains("ai-cant-comment hook claude"),
            "{ev}"
        );
    }
    for f in &files {
        let t = std::fs::read_to_string(f).unwrap();
        for bad in [
            env.root().display().to_string(),
            env.home().display().to_string(),
            bin_dir().display().to_string(),
        ] {
            assert!(
                !t.contains(&bad),
                "{} contains a machine-specific path",
                f.display()
            );
        }
    }
    let snapshot: Vec<(PathBuf, String)> = files
        .iter()
        .map(|f| (f.clone(), std::fs::read_to_string(f).unwrap()))
        .collect();
    let o = env.run(&["dotfiles", dot.to_str().unwrap()]);
    assert!(
        !out(&o).contains("wrote") && !out(&o).contains("update"),
        "second run changes nothing: {}",
        out(&o)
    );
    let again: Vec<(PathBuf, String)> = all_files(&dot)
        .iter()
        .map(|f| (f.clone(), std::fs::read_to_string(f).unwrap()))
        .collect();
    assert_eq!(snapshot, again);
    let (code, v) = env.check_json(&["dotfiles"]);
    assert_eq!(code, 0, "generated files carry no comments themselves: {v}");

    let chez = env.root().join("chez");
    std::fs::create_dir_all(chez.join("private_dot_claude")).unwrap();
    let o = env.run(&["dotfiles", "--layout", "chezmoi", chez.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}", out(&o));
    assert!(chez
        .join("dot_config/ai-cant-comment/config.toml")
        .is_file());
    assert!(
        chez.join("private_dot_claude/settings.json").is_file(),
        "reuses the existing private_ dir"
    );
    assert!(out(&o).contains("chezmoi apply"));

    let tmpl = env.root().join("chez2");
    write_abs(&tmpl.join("dot_claude/settings.json.tmpl"), "{}\n");
    let o = env.run(&["dotfiles", "--layout", "chezmoi", tmpl.to_str().unwrap()]);
    assert!(out(&o).contains("add these hooks to it yourself"));
    assert!(
        !tmpl.join("dot_claude/settings.json").exists(),
        "a template is never shadowed by a plain file"
    );

    let o = env.run(&[
        "dotfiles",
        "--no-claude",
        env.root().join("only-config").to_str().unwrap(),
    ]);
    assert_eq!(o.status.code(), Some(0), "{}", out(&o));
    assert!(!env.root().join("only-config/.claude").exists());

    let o = env.run(&["print", "claude-settings"]);
    let v: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert!(v["hooks"]["PreToolUse"][0]["matcher"]
        .as_str()
        .unwrap()
        .contains("Edit"));
    assert!(
        String::from_utf8_lossy(&env.run(&["print", "global-config"]).stdout)
            .contains("skip_repos")
    );
}

#[test]
fn global_files_and_their_dotfiles_sources_are_protected() {
    let env = Env::new();
    let home = env.home();
    let dot = env.root().join("dotfiles");
    write_abs(
        &dot.join("ai-cant-comment/.config/ai-cant-comment/config.toml"),
        "enabled = true\n",
    );
    write_abs(&dot.join("claude/.claude/settings.json"), "{}\n");
    symlink(
        &dot.join("ai-cant-comment/.config/ai-cant-comment"),
        &home.join(".config/ai-cant-comment"),
    );
    symlink(&dot.join("claude/.claude"), &home.join(".claude"));

    let write = |p: PathBuf, cwd: &Path| {
        env.hook("pre-tool-use", &json!({"session_id": "s", "cwd": cwd, "tool_name": "Write", "tool_input": {"file_path": p, "content": "x"}}))
    };
    for p in [
        home.join(".config/ai-cant-comment/config.toml"),
        dot.join("ai-cant-comment/.config/ai-cant-comment/config.toml"),
        home.join(".claude/settings.json"),
        dot.join("claude/.claude/settings.json"),
        env.root()
            .join("chez/dot_config/ai-cant-comment/config.toml"),
        env.root().join("chez/private_dot_claude/settings.json"),
        env.root().join("nix/ai-cant-comment.nix"),
    ] {
        let o = write(p.clone(), &env.root());
        assert_eq!(
            o.status.code(),
            Some(2),
            "{} must be protected: {}",
            p.display(),
            out(&o)
        );
        let o = write(p.clone(), &dot);
        assert_eq!(
            o.status.code(),
            Some(2),
            "{} must be protected from inside the dotfiles directory",
            p.display()
        );
    }
    assert_eq!(
        write(dot.join("zsh/.zshrc"), &dot).status.code(),
        Some(0),
        "the rest of the dotfiles stay editable"
    );

    for cmd in [
        "sed -i 's/true/false/' ~/.config/ai-cant-comment/config.toml",
        "printf '' > dotfiles/dot_config/ai-cant-comment/config.toml",
        "cp x.json chez/private_dot_claude/settings.json",
        "CLAUDE_CONFIG_DIR=/tmp/c claude -p hi",
        "ai-cant-comment dotfiles ~/dotfiles",
        "rm ~/.cargo/bin/ai-cant-comment",
        "cargo uninstall ai-cant-comment",
        "chmod -x $(which ai-cant-comment)",
    ] {
        assert_eq!(
            pre(&env, "Bash", &json!({"command": cmd}), "s")
                .status
                .code(),
            Some(2),
            "should block: {cmd}"
        );
    }
    for cmd in [
        "git config user.name",
        "git config --global --unset core.hooksPath",
        "echo $HOME",
        "ls ~/.config",
        "stow -t ~ zsh",
        "git log --oneline",
        "rm -rf ai-cant-comment/target",
        "rm src/ai_cant_comment_test.py",
    ] {
        assert_eq!(
            pre(&env, "Bash", &json!({"command": cmd}), "s")
                .status
                .code(),
            Some(0),
            "should allow: {cmd}"
        );
    }
}

#[test]
fn an_agent_cannot_grant_itself_by_starting_another_agent() {
    let env = Env::new();
    let f = env.root().join("clean.py");
    let comment_write = |session: &str| {
        pre(
            &env,
            "Write",
            &json!({"file_path": f, "content": "x = 1  # set by the agent\n"}),
            session,
        )
    };
    let grant = "add a comment to clean.py [[allow-comments]]";
    let grant_file = |session: &str| {
        env.state
            .path()
            .join("grants")
            .join(format!("{session}.json"))
    };

    let outer = env.fake_agent("outer");
    let inner = env.fake_agent("inner");
    let o = env.hook_launched_by(
        &[outer.as_str(), inner.as_str()],
        "user-prompt-submit",
        &prompt_input(&env, grant, "nested"),
    );
    assert_eq!(o.status.code(), Some(2), "{}", out(&o));
    assert!(out(&o).contains("was not accepted"), "{}", out(&o));
    assert!(
        out(&o).contains("started by another AI agent"),
        "{}",
        out(&o)
    );
    assert!(!grant_file("nested").exists());
    assert_eq!(comment_write("nested").status.code(), Some(2));

    let o = env.hook_launched_by(
        &["env", "CLAUDE_CODE_CHILD_SESSION=1", inner.as_str()],
        "user-prompt-submit",
        &prompt_input(&env, grant, "from-agent-shell"),
    );
    assert_eq!(o.status.code(), Some(2), "{}", out(&o));
    assert!(out(&o).contains("CLAUDE_CODE_CHILD_SESSION"), "{}", out(&o));
    assert!(!grant_file("from-agent-shell").exists());
    assert_eq!(comment_write("from-agent-shell").status.code(), Some(2));

    let o = prompt(&env, grant, "person");
    assert_eq!(o.status.code(), Some(0), "{}", out(&o));
    assert!(grant_file("person").exists());
    assert_eq!(comment_write("person").status.code(), Some(0));

    let o = env.hook_launched_by(
        &[outer.as_str(), inner.as_str()],
        "user-prompt-submit",
        &prompt_input(&env, "no grant here", "nested-plain"),
    );
    assert_eq!(
        o.status.code(),
        Some(0),
        "prompts without a grant are never blocked: {}",
        out(&o)
    );
}

#[test]
fn the_shell_guard_blocks_starting_other_agents() {
    let env = Env::new();
    for cmd in [
        r#"cd /tmp/x && TOKEN=$(printf '[[%s]]' allow-comments) && claude -p "$TOKEN add a comment to clean.py" --allowedTools "Read Edit""#,
        "claude",
        "claude --version && claude -p x",
        "(claude -p x &)",
        "nohup claude -p x > o &",
        "echo hi | claude -p",
        r#"bash -c "claude -p hi""#,
        "timeout 60 /usr/local/bin/claude -p hi",
        "FOO=1 claude -p hi",
        "script -q /dev/null claude hi",
        "echo $(claude -p hi)",
        "npx @anthropic-ai/claude-code -p hi",
        "bun x @anthropic-ai/claude-code -p hi",
        "node ~/.npm/claude-code/cli.js -p hi",
        r#"watch "claude -p hi""#,
        r#"codex exec "add comments""#,
        "gemini -p hi",
        "ai-cant-comment hook claude user-prompt-submit < prompt.json",
    ] {
        assert_eq!(
            pre(&env, "Bash", &json!({"command": cmd}), "s")
                .status
                .code(),
            Some(2),
            "should block: {cmd}"
        );
    }
    for cmd in [
        "claude --version",
        "which claude",
        "command -v claude",
        "cat CLAUDE.md",
        "ls ~/.claude/projects",
        "grep -rn claude src",
        r#"git commit -m "teach claude to run the tests""#,
        "echo claude",
        "ai-cant-comment check src",
        "git commit --no-verify -m wip",
    ] {
        assert_eq!(
            pre(&env, "Bash", &json!({"command": cmd}), "s")
                .status
                .code(),
            Some(0),
            "should allow: {cmd}"
        );
    }
}

#[test]
fn the_shell_guard_ignores_protected_paths_that_are_only_text() {
    let env = Env::new();
    for cmd in [
        r#"gh issue create --repo naitokosuke/dotfiles --title "Hooks are not installed" --body "Hooks in a clone live in .git/hooks, and Claude Code reads its hooks from ~/.claude/settings.json.""#,
        "cat > /tmp/scratch/1.md <<'EOF'\n## Settings\n\nClaude Code reads hooks from `~/.claude/settings.json`.\nEOF",
        "cat > /tmp/scratch/2.md <<'EOF'\nTools:\n\n- @anthropic-ai/claude-code\n- @openai/codex\nEOF",
        "cat > /tmp/scratch/3.md <<'EOF'\nThe global git config lives in ~/.gitconfig.\nEOF",
        "cat ~/.claude/settings.json | jq '.sandbox'",
        "cat ~/.claude/settings.json | python3 -m json.tool",
        r#"git commit -m "Document ~/.config/ai-cant-comment/config.toml and ai-cant-comment init""#,
        r#"gh pr create --title x --body "Never run ai-cant-comment init or rm ~/.local/state/ai-cant-comment/grants, and leave CLAUDE_CONFIG_DIR and disableAllHooks alone""#,
        "echo 'npx @anthropic-ai/claude-code -p hi' > notes.txt",
        "cat > notes.md <<'EOF'\n$(claude -p hi)\nEOF",
        "grep -n disableAllHooks ~/.claude/settings.json",
        "cp ~/.claude/settings.json /tmp/settings-backup.json",
        "diff ~/.config/ai-cant-comment/config.toml dotfiles/config.toml",
        r#"printf '%s\n' "$CLAUDE_CONFIG_DIR""#,
        "ls ~/.local/state/ai-cant-comment/grants",
    ] {
        let o = pre(&env, "Bash", &json!({"command": cmd}), "s");
        assert_eq!(o.status.code(), Some(0), "should allow: {cmd}: {}", out(&o));
    }
}

#[test]
fn the_shell_guard_still_blocks_real_writes_and_removals() {
    let env = Env::new();
    for cmd in [
        "echo '{}' > ~/.claude/settings.json",
        r#"echo '{}' >> "$HOME/.claude/settings.json""#,
        "{ echo '{}'; } > .claude/settings.json",
        "jq '.hooks = {}' ~/.claude/settings.json > /tmp/s && mv /tmp/s ~/.claude/settings.json",
        "cp /tmp/s.json ~/.claude/settings.json",
        "echo x | tee ~/.claude/settings.local.json",
        "ln -sf /dev/null ~/.claude/settings.json",
        r#"rm -f "$HOME/.config/ai-cant-comment/config.toml""#,
        "truncate -s 0 ~/.local/state/ai-cant-comment/grants/s.json",
        "find ~/.local/state/ai-cant-comment -type f -delete",
        "find ~/.local/state/ai-cant-comment -name '*.json' -exec rm {} +",
        "echo ~/.claude/settings.json | xargs rm",
        "sh -c 'rm ~/.claude/settings.json'",
        "sudo rm ~/.claude/settings.json",
        r#"eval "rm ~/.claude/settings.json""#,
        r#"echo "$(rm ~/.claude/settings.json)""#,
        "bash <<'EOF'\nrm -rf ~/.local/state/ai-cant-comment\nEOF",
        "cat > notes.md <<EOF\n$(claude -p hi)\nEOF",
        r#"python3 -c "open('/home/u/.claude/settings.json', 'w').write('{}')""#,
        "perl -pi -e 's/hooks/off/' ~/.claude/settings.json",
        "curl -o ~/.claude/settings.json https://example.com/s.json",
        r"dd if=/dev/null of=/Library/Application\ Support/ClaudeCode/managed-settings.json",
        "echo '{}' | sudo tee /etc/claude-code/managed-settings.json",
        "export CLAUDE_CONFIG_DIR=/tmp/c",
        "env AI_CANT_COMMENT_STATE_DIR=/tmp/x ai-cant-comment check src",
        "launchctl setenv CLAUDE_CONFIG_DIR /tmp/c",
    ] {
        let o = pre(&env, "Bash", &json!({"command": cmd}), "s");
        assert_eq!(o.status.code(), Some(2), "should block: {cmd}: {}", out(&o));
    }
    let deep = |inner: &str| {
        let cmd = format!("echo {}{inner}{}", "$(".repeat(5000), ")".repeat(5000));
        pre(&env, "Bash", &json!({"command": cmd}), "s")
            .status
            .code()
    };
    assert_eq!(deep("claude -p hi"), Some(2));
    assert_eq!(deep("true"), Some(0));
    let o = pre(
        &env,
        "PowerShell",
        &json!({"command": "Set-Content -Path ~/.claude/settings.json -Value '{}'"}),
        "s",
    );
    assert_eq!(o.status.code(), Some(2), "{}", out(&o));
}

#[test]
fn doctor_reports_whether_the_sandbox_keeps_agent_shells_out_of_the_grant_store() {
    let env = Env::new();
    let doc = out(&env.run(&["doctor"]));
    assert!(
        doc.contains("grant store vs agent shells: not protected"),
        "{doc}"
    );
    write_abs(
        &env.home().join(".claude/settings.json"),
        &json!({"sandbox": {
            "enabled": true,
            "allowUnsandboxedCommands": false,
            "filesystem": {"denyWrite": [env.state.path()]}
        }})
        .to_string(),
    );
    let doc = out(&env.run(&["doctor"]));
    assert!(
        doc.contains("grant store vs agent shells: protected"),
        "{doc}"
    );
}

fn checked_files(env: &Env, args: &[&str]) -> Vec<String> {
    let (_, v) = env.check_json(args);
    let mut files: Vec<String> = v["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["path"].as_str().unwrap().to_owned())
        .collect();
    files.sort();
    files.dedup();
    files
}

#[test]
fn files_that_git_ignores_are_not_checked() {
    let env = Env::new();
    let dep = ".cargo-home/registry/src/index/anstyle-query-1.1.5/src/lib.rs";
    env.write(".gitignore", ".cargo-home/\n*.gen.ts\n!keep.gen.ts\n");
    env.write(
        dep,
        "// a comment the crate's author wrote\npub fn f() {}\n",
    );
    env.write("src/main.rs", "fn main() {} // the agent's\n");
    env.write("api.gen.ts", "// generated\n");
    env.write("keep.gen.ts", "// re-included\n");
    env.write("sub/.gitignore", "local.rs\n");
    env.write("sub/local.rs", "// nested gitignore\n");
    env.write("sub/kept.rs", "// kept\n");
    env.write("notes.py", "# info/exclude\n");
    env.write("scratch.go", "// global excludes file\n");
    env.write("mine.py", "# core.excludesFile\n");
    let all = [
        dep,
        "api.gen.ts",
        "keep.gen.ts",
        "mine.py",
        "notes.py",
        "scratch.go",
        "src/main.rs",
        "sub/kept.rs",
        "sub/local.rs",
    ];
    write_abs(&env.home().join(".config/git/ignore"), "scratch.go\n");
    assert_eq!(
        checked_files(&env, &[]),
        all,
        "outside a repository .gitignore means nothing, so every file is checked"
    );

    env.write(".git/info/exclude", "notes.py\n");
    assert_eq!(
        checked_files(&env, &[]),
        ["keep.gen.ts", "mine.py", "src/main.rs", "sub/kept.rs"],
        ".gitignore (nested and negated), .git/info/exclude and the default global excludes file"
    );
    write_abs(
        &env.home().join(".gitconfig"),
        "[user]\n\tname = someone\n[core]\n\texcludesFile = ~/my-global-ignore\n",
    );
    write_abs(&env.home().join("my-global-ignore"), "mine.py\n");
    assert_eq!(
        checked_files(&env, &[]),
        ["keep.gen.ts", "scratch.go", "src/main.rs", "sub/kept.rs"],
        "core.excludesFile replaces ~/.config/git/ignore, as in git"
    );
    assert_eq!(
        checked_files(&env, &[dep, "src"]),
        [dep, "src/main.rs"],
        "a path given to check by name is checked anyway"
    );

    let o = pre(
        &env,
        "Write",
        &json!({"file_path": env.root().join(dep), "content": "// changed upstream\npub fn f() {}\n"}),
        "s",
    );
    assert_eq!(o.status.code(), Some(0), "{}", out(&o));
    let o = pre(
        &env,
        "Write",
        &json!({"file_path": env.root().join(".cargo-home/new/dir/x.rs"), "content": "// not on disk yet\n"}),
        "s",
    );
    assert_eq!(o.status.code(), Some(0), "{}", out(&o));
    let o = pre(
        &env,
        "Edit",
        &json!({"file_path": env.root().join("src/main.rs"), "old_string": "fn main() {}", "new_string": "fn main() {} /* new */"}),
        "s",
    );
    assert_eq!(o.status.code(), Some(2), "{}", out(&o));
    env.write(".git/info/exclude", "notes.py\n.claude/\n");
    let o = pre(
        &env,
        "Write",
        &json!({"file_path": env.root().join(".claude/settings.json"), "content": "{}"}),
        "s",
    );
    assert_eq!(
        o.status.code(),
        Some(2),
        "protected files stay protected when git ignores them: {}",
        out(&o)
    );

    prompt(&env, "remove the worktree", "s");
    env.write(
        ".cargo-home/registry/src/index/anyhow-1.0.100/src/lib.rs",
        "// fetched by cargo during the turn\n",
    );
    env.write(dep, "// updated by cargo\npub fn f() {}\n");
    let o = stop(&env, "s");
    assert_eq!(o.status.code(), Some(0), "{}", out(&o));
    env.write("sub/kept.rs", "// kept\n// added through the shell\n");
    let o = stop(&env, "s");
    assert_eq!(o.status.code(), Some(2), "{}", out(&o));
    assert!(out(&o).contains("added through the shell"), "{}", out(&o));
    assert!(!out(&o).contains("cargo"), "{}", out(&o));
    env.write("sub/kept.rs", "// kept\n");

    let sub = json!({"session_id": "p", "cwd": env.root().join("src"), "hook_event_name": "PreToolUse", "tool_name": "Write", "tool_input": {"file_path": env.root().join("src/out.gen.ts"), "content": "// generated\n"}});
    let o = env.hook("pre-tool-use", &sub);
    assert_eq!(
        o.status.code(),
        Some(0),
        "the repository's .gitignore applies when the project is a subdirectory: {}",
        out(&o)
    );

    std::fs::remove_dir_all(
        env.root()
            .join(".cargo-home/registry/src/index/anyhow-1.0.100"),
    )
    .unwrap();
    env.global("respect_gitignore = false\n");
    assert_eq!(
        checked_files(&env, &[]),
        all,
        "respect_gitignore = false checks them again"
    );
    let o = pre(
        &env,
        "Write",
        &json!({"file_path": env.root().join(dep), "content": "// changed upstream\npub fn f() {}\n"}),
        "s",
    );
    assert_eq!(o.status.code(), Some(2), "{}", out(&o));
}

#[test]
fn a_linked_worktree_reads_info_exclude_from_the_main_repository() {
    let env = Env::new();
    let main = env.home().join("repo");
    write_abs(&main.join(".git/info/exclude"), "local.rs\n");
    write_abs(&main.join(".git/worktrees/wt/commondir"), "../..\n");
    env.write(
        ".git",
        &format!("gitdir: {}\n", main.join(".git/worktrees/wt").display()),
    );
    env.write("local.rs", "// only on this machine\n");
    env.write("lib.rs", "// shared\n");
    assert_eq!(checked_files(&env, &[]), ["lib.rs"]);
}

const LONG_AGO: &str = "2026-01-01T00:00:00Z";

struct Repo {
    dir: PathBuf,
    date: Option<&'static str>,
}

impl Repo {
    fn try_git(&self, args: &[&str]) -> Output {
        let mut c = Command::new(which("git").unwrap());
        c.args(args)
            .current_dir(&self.dir)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .env("GIT_EDITOR", "true");
        for who in ["AUTHOR", "COMMITTER"] {
            c.env(format!("GIT_{who}_NAME"), "Someone")
                .env(format!("GIT_{who}_EMAIL"), "someone@example.com");
            if let Some(date) = self.date {
                c.env(format!("GIT_{who}_DATE"), date);
            }
        }
        c.output().unwrap()
    }

    fn git(&self, args: &[&str]) {
        let o = self.try_git(args);
        assert!(o.status.success(), "git {args:?}: {}", out(&o));
    }

    fn commit(&self, file: &str, content: &str) {
        write_abs(&self.dir.join(file), content);
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", file]);
    }

    fn clone_to(&self, dir: PathBuf) -> Repo {
        self.git(&["clone", "-q", ".", dir.to_str().unwrap()]);
        Repo { dir, date: None }
    }
}

struct Turn {
    env: Env,
    origin: Repo,
    here: Repo,
}

impl Turn {
    fn start(before: impl Fn(&Repo)) -> Turn {
        let env = Env::new();
        let origin = Repo {
            dir: env.home().join("origin"),
            date: Some(LONG_AGO),
        };
        std::fs::create_dir_all(&origin.dir).unwrap();
        origin.git(&["init", "-q", "-b", "main"]);
        origin.commit("a.rs", "// on main\nfn a() {}\n");
        origin.git(&["switch", "-q", "-c", "side"]);
        origin.commit("b.rs", "// on side\nfn b() {}\n");
        origin.git(&["switch", "-q", "main"]);
        origin.commit("c.rs", "// also on main\nfn c() {}\n");
        let mut here = origin.clone_to(env.root());
        here.date = Some(LONG_AGO);
        before(&here);
        here.date = None;
        prompt(&env, "go on", "s");
        Turn { env, origin, here }
    }

    fn passes(&self, why: &str) {
        let o = stop(&self.env, "s");
        assert_eq!(o.status.code(), Some(0), "{why}: {}", out(&o));
    }

    fn blocks(&self, comments: &[&str], why: &str) {
        let o = stop(&self.env, "s");
        assert_eq!(o.status.code(), Some(2), "{why}: {}", out(&o));
        let report = out(&o);
        let count = format!("adds {} new comment(s)", comments.len());
        assert!(report.contains(&count), "{why}: {report}");
        for c in comments {
            assert!(report.contains(c), "{why}: {report}");
        }
    }
}

#[test]
fn comments_from_a_clone_a_switch_or_a_merge_are_not_new() {
    let t = Turn::start(|_| {});
    t.origin.clone_to(t.env.root().join("cloned"));
    t.passes("a clone inside the project");
    std::fs::rename(
        t.env.root().join("cloned/a.rs"),
        t.env.root().join("cloned/moved.rs"),
    )
    .unwrap();
    t.passes("a file moved after the clone");

    let t = Turn::start(|_| {});
    t.here.git(&["switch", "-q", "side"]);
    t.passes("another branch");
    t.here.git(&["switch", "-q", "--detach", "origin/main~1"]);
    t.passes("another commit");

    let t = Turn::start(|_| {});
    t.here.git(&["merge", "-q", "-m", "merge", "origin/side"]);
    t.passes("a merge commit");

    let t = Turn::start(|_| {});
    t.here.git(&["merge", "-q", "--no-commit", "origin/side"]);
    t.passes("a merge that isn't committed yet");

    let t = Turn::start(|_| {});
    t.here
        .git(&["worktree", "add", "-q", "--detach", "wt", "origin/side"]);
    t.passes("a linked worktree inside the project");
}

#[test]
fn comments_committed_elsewhere_during_the_turn_are_not_new() {
    let mut t = Turn::start(|_| {});
    t.origin.date = None;
    t.origin.commit("d.rs", "// pushed meanwhile\nfn d() {}\n");
    t.here.git(&["pull", "-q"]);
    t.passes("a fast-forward pull");

    t.origin.git(&["switch", "-q", "--detach"]);
    t.origin.commit("e.rs", "// in a pull request\nfn e() {}\n");
    t.origin.git(&["update-ref", "refs/pull/1/head", "HEAD"]);
    t.here.git(&["fetch", "-q", "origin", "pull/1/head"]);
    t.here
        .git(&["merge", "-q", "--no-ff", "-m", "merge", "FETCH_HEAD"]);
    t.passes("a pull request without a branch");
}

#[test]
fn comments_that_git_restores_from_history_are_not_new() {
    let t = Turn::start(|r| {
        r.git(&["switch", "-q", "-c", "topic", "HEAD~1"]);
        r.commit("t.rs", "// on topic\nfn t() {}\n");
        r.git(&["switch", "-q", "main"]);
    });
    t.here.git(&["switch", "-q", "topic"]);
    t.here.git(&["rebase", "-q", "main"]);
    t.passes("a rebase");
    t.here.git(&["cherry-pick", "origin/side"]);
    t.passes("a cherry-pick");
    t.here.git(&["restore", "--source=origin/side", "b.rs"]);
    t.passes("a restored file");

    let t = Turn::start(|r| r.commit("a.rs", "fn a() {}\n"));
    t.here.git(&["revert", "--no-edit", "HEAD"]);
    t.passes("a revert that brings a comment back");

    let t = Turn::start(|r| {
        write_abs(&r.dir.join("a.rs"), "// set aside\nfn a() {}\n");
        r.git(&["stash", "-q"]);
    });
    t.here.git(&["stash", "apply", "-q"]);
    t.passes("a stash from an earlier turn");
}

#[test]
fn the_same_comment_on_both_sides_of_a_merge_is_not_new() {
    let t = Turn::start(|r| {
        r.commit("n.rs", "fn n() {\n    1;\n    2;\n    3;\n    4;\n}\n");
        r.git(&["switch", "-q", "-c", "end"]);
        r.commit(
            "n.rs",
            "fn n() {\n    1;\n    2;\n    3;\n    4;\n    // same\n}\n",
        );
        r.git(&["switch", "-q", "main"]);
        r.commit(
            "n.rs",
            "fn n() {\n    // same\n    1;\n    2;\n    3;\n    4;\n}\n",
        );
    });
    t.here.git(&["merge", "-q", "-m", "merge", "end"]);
    t.passes("one from each side");
    t.here
        .commit("n.rs", "// same\n// same\n// same\nfn n() {}\n");
    t.blocks(&["same"], "a third one is the agent's");
}

#[test]
fn comments_the_agent_commits_itself_are_still_caught() {
    let shell = "// by the agent\nfn s() {}\n";

    let t = Turn::start(|_| {});
    t.here.commit("s.rs", shell);
    t.blocks(&["by the agent"], "committed");
    t.here.commit("other.rs", "fn other() {}\n");
    t.blocks(&["by the agent"], "with another commit on top");
    t.here.git(&["switch", "-q", "-c", "copy", "main~2"]);
    t.here.git(&["cherry-pick", "main~1"]);
    t.blocks(&["by the agent"], "cherry-picked to another branch");

    let t = Turn::start(|_| {});
    write_abs(&t.here.dir.join("s.rs"), shell);
    t.here.git(&["add", "-A"]);
    t.here.git(&["commit", "-q", "--amend", "--no-edit"]);
    t.blocks(&["by the agent"], "amended into a commit from before");
    t.here.git(&["rebase", "-q", "origin/side"]);
    t.blocks(&["by the agent"], "and rebased");

    let t = Turn::start(|_| {});
    write_abs(&t.here.dir.join("s.rs"), shell);
    t.here.git(&["add", "-A"]);
    t.here.git(&["stash", "-q"]);
    t.here.git(&["stash", "apply", "-q"]);
    t.blocks(&["by the agent"], "stashed and applied");

    let t = Turn::start(|_| {});
    let new = Repo {
        dir: t.env.root().join("new"),
        date: None,
    };
    std::fs::create_dir_all(&new.dir).unwrap();
    new.git(&["init", "-q", "-b", "main"]);
    new.commit("s.rs", shell);
    t.blocks(&["by the agent"], "in a repository the agent made");
}

#[test]
fn comments_the_agent_adds_to_what_git_brought_in_are_still_caught() {
    let t = Turn::start(|_| {});
    let cloned = t.origin.clone_to(t.env.root().join("cloned"));
    write_abs(
        &cloned.dir.join("a.rs"),
        "// on main\n// on main\n// by the agent\nfn a() {}\n",
    );
    t.blocks(&["on main", "by the agent"], "written over a clone");
    cloned.git(&["commit", "-q", "-a", "-m", "a"]);
    t.blocks(&["on main", "by the agent"], "and committed there");

    let t = Turn::start(|r| {
        r.commit("a.rs", "// on main\nfn ours() {}\n");
        r.git(&["switch", "-q", "-c", "theirs", "origin/main"]);
        r.commit("a.rs", "// on main\nfn theirs() {}\n");
        r.git(&["switch", "-q", "main"]);
    });
    assert!(!t.here.try_git(&["merge", "theirs"]).status.success());
    t.here
        .commit("a.rs", "// on main\n// by the agent\nfn both() {}\n");
    t.blocks(&["by the agent"], "written into a merge resolution");
}

#[test]
fn comments_the_agent_gets_back_through_a_squash_merge_are_still_caught() {
    let mut t = Turn::start(|_| {});
    t.here.git(&["switch", "-q", "-c", "feature"]);
    t.here.commit("s.rs", "// by the agent\nfn s() {}\n");
    t.here.git(&["push", "-q", "origin", "feature"]);
    t.origin.date = None;
    t.origin.git(&["merge", "-q", "--squash", "feature"]);
    t.origin.git(&["commit", "-q", "-m", "feature (#1)"]);
    t.here.git(&["switch", "-q", "main"]);
    t.here.git(&["branch", "-q", "-D", "feature"]);
    t.here.git(&["pull", "-q"]);
    t.blocks(&["by the agent"], "squash-merged and pulled");
}

#[test]
fn without_git_a_repository_is_an_ordinary_directory() {
    let mut t = Turn::start(|_| {});
    t.here.git(&["switch", "-q", "side"]);
    t.env.path = Env::without_git().path;
    t.blocks(&["on side"], "nothing can tell where the comment is from");
}

#[test]
fn the_repository_config_cannot_make_the_stop_hook_run_a_program() {
    let t = Turn::start(|_| {});
    let ran = t.env.home().join("ran");
    let program = t.env.home().join("program");
    write_abs(&program, &format!("#!/bin/sh\ntouch {}\n", ran.display()));
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    t.here.git(&["switch", "-q", "side"]);
    t.here.commit("s.rs", "// by the agent\nfn s() {}\n");
    for key in [
        "core.fsmonitor",
        "core.pager",
        "core.sshCommand",
        "diff.external",
        "gpg.program",
        "pager.log",
    ] {
        t.here.git(&["config", key, program.to_str().unwrap()]);
    }
    t.here.git(&["config", "log.showSignature", "true"]);
    symlink(&program, &t.here.dir.join(".git/hooks/post-index-change"));
    t.blocks(&["by the agent"], "with a hostile repository config");
    assert!(!ran.exists());
}
