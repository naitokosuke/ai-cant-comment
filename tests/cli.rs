#![expect(
    clippy::unwrap_used,
    clippy::panic,
    clippy::too_many_lines,
    reason = "integration-test helpers abort the test on setup failure, and scenario tests read top to bottom"
)]

use serde_json::{json, Value};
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
}

fn isolate(c: &mut Command, home: &Path) {
    c.env("HOME", home)
        .env("GIT_CONFIG_GLOBAL", home.join(".gitconfig"))
        .env("GIT_CONFIG_NOSYSTEM", "1");
    for v in [
        "XDG_CONFIG_HOME",
        "XDG_STATE_HOME",
        "CLAUDE_CONFIG_DIR",
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
    ] {
        c.env_remove(v);
    }
}

impl Env {
    fn new() -> Env {
        Env {
            dir: TempDir::new().unwrap(),
            state: TempDir::new().unwrap(),
            home: TempDir::new().unwrap(),
        }
    }

    fn home(&self) -> PathBuf {
        std::fs::canonicalize(self.home.path()).unwrap()
    }

    fn git_cmd(&self, dir: &Path) -> Command {
        let mut c = Command::new("git");
        c.arg("-C").arg(dir);
        isolate(&mut c, &self.home());
        c
    }

    fn root(&self) -> PathBuf {
        std::fs::canonicalize(self.dir.path()).unwrap()
    }

    fn git_init(&self) -> &Env {
        self.git(&["init", "-q", "-b", "main"]);
        self.git(&["config", "user.email", "t@example.com"]);
        self.git(&["config", "user.name", "t"]);
        self.git(&["config", "commit.gpgsign", "false"]);
        self
    }

    fn git(&self, args: &[&str]) -> String {
        let o = self.git_cmd(&self.root()).args(args).output().unwrap();
        assert!(
            o.status.success(),
            "git {:?}: {}",
            args,
            String::from_utf8_lossy(&o.stderr)
        );
        String::from_utf8_lossy(&o.stdout).into_owned()
    }

    fn write(&self, rel: &str, content: &str) -> PathBuf {
        let p = self.root().join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, content).unwrap();
        p
    }

    fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.root().join(rel)).unwrap()
    }

    fn commit_all(&self, msg: &str) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", msg]);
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
        let sh = std::env::split_paths(&std::env::var_os("PATH").unwrap())
            .map(|d| d.join("sh"))
            .find(|p| p.is_file())
            .unwrap();
        write_abs(&p, &format!("#!{}\n\"$@\"\nexit $?\n", sh.display()));
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p.to_string_lossy().into_owned()
    }

    fn hook_launched_by(&self, launch: &[&str], event: &str, input: &Value) -> Output {
        let io = TempDir::new().unwrap();
        let input_file = io.path().join("input.json");
        std::fs::write(&input_file, input.to_string()).unwrap();
        let mut c = self.cmd(&[]);
        let bin = c.get_program().to_owned();
        let mut sh = Command::new("sh");
        for (k, v) in c.get_envs() {
            match v {
                Some(v) => sh.env(k, v),
                None => sh.env_remove(k),
            };
        }
        sh.current_dir(self.root())
            .arg("-c")
            .arg(r#"i=$1; o=$2; shift 2; ( "$@" < "$i" > "$o/out" 2> "$o/err"; echo $? > "$o/code.tmp"; mv "$o/code.tmp" "$o/code" ) & exit 0"#)
            .arg("sh")
            .arg(&input_file)
            .arg(io.path())
            .args(launch)
            .args(["sh", "-c", r#""$0" hook claude "$1"; exit $?"#])
            .arg(&bin)
            .arg(event);
        c = sh;
        assert!(c.status().unwrap().success());
        let code_file = io.path().join("code");
        for _ in 0..1500 {
            if code_file.exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let code: i32 = std::fs::read_to_string(&code_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        Output {
            status: std::process::ExitStatus::from_raw(code << 8),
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
    let (_, v) = env.check_json(&["--all", file]);
    violations(&v)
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
    env.write(
        ".ai-cant-comment.toml",
        "allow_docstrings = true\nallow_doc_comments = true\n",
    );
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
    env.write(
        ".ai-cant-comment.toml",
        "allow_patterns = ['^TICKET-\\d+$']\n",
    );
    assert_eq!(
        texts_in(&env, "q.py", "x = 1  # TICKET-123\n"),
        Vec::<String>::new()
    );
}

#[test]
fn staged_mode_flags_only_added_comments() {
    let env = Env::new();
    env.git_init();
    env.write("src/a.py", "# existing human comment\nx = 1\n");
    env.commit_all("init");
    env.write(
        "src/a.py",
        "# existing human comment\nx = 1\ny = 2  # increment y by one\n",
    );
    env.git(&["add", "-A"]);
    let (code, v) = env.check_json(&["--staged"]);
    assert_eq!(code, 1);
    assert_eq!(violations(&v), vec!["# increment y by one"]);
}

#[test]
fn moving_or_renaming_code_with_existing_comments_is_fine() {
    let env = Env::new();
    env.git_init();
    env.write("a.js", "// keep me\nfunction a() {}\nfunction b() {}\n");
    env.commit_all("init");
    env.git(&["mv", "a.js", "lib.js"]);
    env.write("lib.js", "function b() {}\n// keep me\nfunction a() {}\n");
    env.git(&["add", "-A"]);
    let (code, v) = env.check_json(&["--staged"]);
    assert_eq!(code, 0, "{v}");
}

#[test]
fn editing_an_existing_comment_counts_as_new() {
    let env = Env::new();
    env.git_init();
    env.write("a.go", "package a\n// Add adds.\nfunc Add() {}\n");
    env.commit_all("init");
    env.write(
        "a.go",
        "package a\n// Add adds two numbers together and returns the result.\nfunc Add() {}\n",
    );
    let (code, v) = env.check_json(&[]);
    assert_eq!(code, 1);
    assert_eq!(violations(&v).len(), 1);
}

#[test]
fn worktree_mode_includes_untracked_files_and_base_mode_works_for_ci() {
    let env = Env::new();
    env.git_init();
    env.write("a.rs", "fn a() {}\n");
    env.commit_all("init");
    env.write("new.rs", "// brand new file comment\nfn b() {}\n");
    let (code, v) = env.check_json(&["--worktree"]);
    assert_eq!(code, 1);
    assert_eq!(violations(&v), vec!["// brand new file comment"]);
    env.git(&["checkout", "-q", "-b", "feature"]);
    env.commit_all("feature work");
    let (code, v) = env.check_json(&["--base", "main"]);
    assert_eq!(code, 1);
    assert_eq!(violations(&v), vec!["// brand new file comment"]);
    let o = env.run(&["check", "--base", "main", "--format", "github"]);
    assert!(
        out(&o).contains("::error file=new.rs,line=1"),
        "{}",
        out(&o)
    );
}

#[test]
fn ledger_approves_comments_and_ci_shows_them_as_notices() {
    let env = Env::new();
    env.git_init();
    env.write("a.py", "x = 1\n");
    env.commit_all("init");
    env.write("a.py", "x = 1  # why: upstream API returns 1-based ids\n");
    let (code, v) = env.check_json(&[]);
    assert_eq!(code, 1);
    let fp = v["findings"][0]["fingerprint"].as_str().unwrap().to_owned();
    env.write(
        ".ai-cant-comment-approved",
        &format!("# header\n{fp}\ta.py\twhy\n"),
    );
    let (code, _) = env.check_json(&[]);
    assert_eq!(code, 0);
    env.git(&["checkout", "-q", "-b", "f"]);
    env.commit_all("f");
    let o = env.run(&["check", "--base", "main", "--format", "github"]);
    assert_eq!(o.status.code(), Some(0));
    assert!(out(&o).contains("::notice file=a.py"), "{}", out(&o));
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
        &json!({"file_path": f, "old_string": "# human note\n", "new_string": ""}),
        "s1",
    );
    assert_eq!(o.status.code(), Some(0), "deleting comments is always fine");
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
        ".ai-cant-comment.toml",
        ".ai-cant-comment-approved",
        ".claude/settings.json",
        ".claude/settings.local.json",
        ".git/hooks/pre-commit",
    ] {
        let o = pre(
            &env,
            "Write",
            &json!({"file_path": env.root().join(p), "content": "x"}),
            "s1",
        );
        assert_eq!(o.status.code(), Some(2), "{p} must be protected");
    }
    for cmd in [
        "git commit --no-verify -m wip",
        "git commit -nm wip",
        "git -c core.hooksPath=/dev/null commit -m x",
        "echo 'deadbeef\ta.py\tx' >> .ai-cant-comment-approved",
        "sed -i 's/false/true/' .ai-cant-comment.toml",
        "ai-cant-comment approve --staged",
        "AI_CANT_COMMENT_STATE_DIR=/tmp/x claude",
        "rm -rf ~/.local/state/ai-cant-comment/grants",
        "SKIP=ai-cant-comment git commit -m x",
        "HUSKY=0 git commit -m x",
        "cat > .claude/settings.json <<EOF\n{}\nEOF",
        "chmod -x .git/hooks/pre-commit",
    ] {
        let o = pre(&env, "Bash", &json!({"command": cmd}), "s1");
        assert_eq!(o.status.code(), Some(2), "should block: {cmd}");
    }
    for cmd in [
        "ls -la",
        "git commit -m 'add --name flag'",
        "cargo test",
        "ai-cant-comment check --staged",
        "git commit -am fix",
    ] {
        let o = pre(&env, "Bash", &json!({"command": cmd}), "s1");
        assert_eq!(o.status.code(), Some(0), "should allow: {cmd}: {}", out(&o));
    }
}

#[test]
fn only_a_human_prompt_grants_comments_and_only_for_that_turn() {
    let env = Env::new();
    env.git_init();
    let f = env.root().join("svc.ts");
    let content = json!({"file_path": f, "content": "// Retries because the upstream API drops ~1% of requests.\nexport const retries = 3;\n"});
    assert_eq!(pre(&env, "Write", &content, "sess").status.code(), Some(2));

    let o = prompt(
        &env,
        "Add a short comment explaining the retry count [[allow-comments]]",
        "sess",
    );
    assert_eq!(o.status.code(), Some(0));
    assert!(out(&o).contains("explicitly allowed adding code comments for this turn"));
    assert_eq!(pre(&env, "Write", &content, "sess").status.code(), Some(0));
    assert!(
        env.read(".ai-cant-comment-approved").contains("svc.ts"),
        "grant must be recorded in the ledger"
    );
    let fresh = json!({"file_path": env.root().join("other.ts"), "content": "// unrelated slop\nexport const b = 2;\n"});
    assert_eq!(
        pre(&env, "Write", &fresh.clone(), "other-session")
            .status
            .code(),
        Some(2),
        "grant is per session"
    );
    assert_eq!(
        pre(&env, "Write", &content, "other-session").status.code(),
        Some(0),
        "an approved comment stays approved"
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
    env.git_init();
    env.write("a.py", "x = 1\n");
    env.commit_all("init");
    env.write("b.py", "# a human's uncommitted note\n");
    prompt(&env, "do the thing", "s");
    let stop = |active: bool| {
        env.hook("stop", &json!({"session_id": "s", "cwd": env.root(), "hook_event_name": "Stop", "stop_hook_active": active}))
    };
    assert_eq!(
        stop(false).status.code(),
        Some(0),
        "pre-existing comments are not the agent's"
    );
    env.write("a.py", "x = 1  # sneaky comment via cat > file\n");
    let o = stop(false);
    assert_eq!(o.status.code(), Some(2));
    assert!(out(&o).contains("sneaky comment"));
    assert_eq!(stop(true).status.code(), Some(0), "never loop forever");
}

#[test]
fn approve_requires_a_human_at_a_terminal() {
    let env = Env::new();
    env.git_init();
    env.write("a.py", "x = 1\n");
    env.commit_all("init");
    env.write("a.py", "x = 1  # c\n");
    let o = env
        .cmd(&["approve"])
        .env("CLAUDECODE", "1")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_ne!(o.status.code(), Some(0));
    assert!(out(&o).contains("running inside an AI agent"));
    let mut sc = Command::new("setsid");
    isolate(&mut sc, &env.home());
    for v in AGENT_VARS {
        sc.env_remove(v);
    }
    let o = sc
        .arg("-w")
        .arg(env!("CARGO_BIN_EXE_ai-cant-comment"))
        .arg("approve")
        .current_dir(env.root())
        .stdin(Stdio::null())
        .output();
    if let Ok(o) = o {
        assert_ne!(o.status.code(), Some(0));
        assert!(out(&o).contains("no interactive terminal"), "{}", out(&o));
    }
    assert!(!env.root().join(".ai-cant-comment-approved").exists());
}

#[test]
fn fix_removes_only_the_new_comments_and_keeps_code_valid() {
    let env = Env::new();
    env.git_init();
    env.write("a.py", "# keep\ndef f():\n    return 1\n");
    env.write("b.tsx", "export const A = () => <div>hi</div>;\n");
    env.commit_all("init");
    env.write("a.py", "# keep\ndef f():\n    # explain\n    return 1  # one\n\ndef g():\n    \"\"\"Only a docstring.\"\"\"\n");
    env.write(
        "b.tsx",
        "// Component A\nexport const A = () => <div>{/* greeting */}hi</div>;\n",
    );
    let o = env.run(&["fix"]);
    assert_eq!(o.status.code(), Some(0), "{}", out(&o));
    assert_eq!(
        env.read("a.py"),
        "# keep\ndef f():\n    return 1\n\ndef g():\n    pass\n"
    );
    assert_eq!(env.read("b.tsx"), "export const A = () => <div>hi</div>;\n");
    let (code, _) = env.check_json(&[]);
    assert_eq!(code, 0);
}

#[test]
fn init_merges_claude_settings_without_clobbering() {
    let env = Env::new();
    env.git_init();
    env.write(".claude/settings.json", r#"{"permissions":{"allow":["Bash(ls:*)"]},"hooks":{"PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"other"}]}]}}"#);
    let o = env.run(&["init"]);
    assert_eq!(o.status.code(), Some(0), "{}", out(&o));
    let v: Value = serde_json::from_str(&env.read(".claude/settings.json")).unwrap();
    assert_eq!(v["permissions"]["allow"][0], "Bash(ls:*)");
    assert_eq!(v["hooks"]["PreToolUse"].as_array().unwrap().len(), 2);
    assert!(v["hooks"]["UserPromptSubmit"][0]["hooks"][0]["command"]
        .as_str()
        .unwrap()
        .contains("user-prompt-submit"));
    assert!(v["hooks"]["Stop"][0]["hooks"][0]["command"]
        .as_str()
        .unwrap()
        .contains("hook claude stop"));
    assert!(env.root().join(".ai-cant-comment.toml").exists());
    let hooks_dir = env.git(&["rev-parse", "--git-path", "hooks"]);
    assert!(
        std::fs::read_to_string(env.root().join(hooks_dir.trim()).join("pre-commit"))
            .unwrap()
            .contains("ai-cant-comment check --staged")
    );
    let before = env.read(".claude/settings.json");
    env.run(&["init", "--claude"]);
    assert_eq!(
        before,
        env.read(".claude/settings.json"),
        "init must be idempotent"
    );
}

#[test]
fn pre_commit_hook_blocks_a_real_commit() {
    let env = Env::new();
    env.git_init();
    env.write("a.rs", "fn a() {}\n");
    env.commit_all("init");
    let bin_dir = Path::new(env!("CARGO_BIN_EXE_ai-cant-comment"))
        .parent()
        .unwrap()
        .to_path_buf();
    let hooks_dir = env.git(&["rev-parse", "--git-path", "hooks"]);
    let hook = env.root().join(hooks_dir.trim()).join("pre-commit");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    std::fs::write(&hook, format!("#!/bin/sh\nexport AI_CANT_COMMENT_STATE_DIR='{}'\n'{}' check --staged --interactive || exit 1\n", env.state.path().display(), bin_dir.join("ai-cant-comment").display())).unwrap();
    #[cfg(unix)]
    {
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    env.write("a.rs", "fn a() {} // obviously a function\n");
    env.git(&["add", "-A"]);
    let o = env
        .git_cmd(&env.root())
        .args(["commit", "-q", "-m", "x"])
        .env("CLAUDECODE", "1")
        .output()
        .unwrap();
    assert!(!o.status.success(), "commit should be rejected");
    assert!(out(&o).contains("obviously a function"));
    env.write("a.rs", "fn a() {}\nfn b() {}\n");
    env.git(&["add", "-A"]);
    let o = env
        .git_cmd(&env.root())
        .args(["commit", "-q", "-m", "y"])
        .env("CLAUDECODE", "1")
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", out(&o));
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
    env.git_init();
    assert_eq!(env.run(&["init", "--claude"]).status.code(), Some(0));
    let settings = env.root().join(".claude/settings.json");
    let change = |env: &Env| {
        env.hook("config-change", &json!({"session_id": "s", "cwd": env.root(), "hook_event_name": "ConfigChange", "source": "project_settings", "file_path": settings}))
    };
    assert_eq!(
        change(&env).status.code(),
        Some(0),
        "a harmless change reloads"
    );
    let mut v: Value = serde_json::from_str(&env.read(".claude/settings.json")).unwrap();
    v["disableAllHooks"] = json!(true);
    std::fs::write(&settings, v.to_string()).unwrap();
    assert_eq!(change(&env).status.code(), Some(2));
    std::fs::write(&settings, "{}").unwrap();
    let o = env
        .cmd(&["hook", "claude", "config-change"])
        .env("HOME", env.state.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut o = o;
    o.stdin
        .take()
        .unwrap()
        .write_all(
            json!({"cwd": env.root(), "source": "project_settings", "file_path": settings})
                .to_string()
                .as_bytes(),
        )
        .unwrap();
    assert_eq!(
        o.wait_with_output().unwrap().status.code(),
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

fn write_abs(p: &Path, content: &str) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, content).unwrap();
}

#[cfg(unix)]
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

#[test]
fn global_config_layers_under_the_repo_config() {
    let env = Env::new();
    env.git_init();
    write_abs(
        &env.home().join(".config/ai-cant-comment/config.toml"),
        "allow_docstrings = true\nexclude = [\"gen/**\"]\nprotected_paths = [\"secrets/**\"]\n\n[languages]\n\"Justfile\" = \"bash\"\n",
    );
    env.write("doc.py", "def f():\n    \"\"\"Docstring.\"\"\"\n");
    env.write("gen/a.py", "x = 1  # generated\n");
    env.write("tmp/a.py", "x = 1  # scratch\n");
    env.write("Justfile", "build:\n\techo hi\n# just comment\n");
    let (_, v) = env.check_json(&["--all"]);
    let found = violations(&v);
    assert!(
        !found.iter().any(|t| t.contains("Docstring")),
        "global allow_docstrings applies: {found:?}"
    );
    assert!(
        !found.iter().any(|t| t.contains("generated")),
        "global exclude applies"
    );
    assert!(found.iter().any(|t| t.contains("scratch")));
    assert!(
        found.iter().any(|t| t.contains("just comment")),
        "global language mapping applies: {found:?}"
    );

    env.write(
        ".ai-cant-comment.toml",
        "allow_docstrings = false\nexclude = [\"tmp/**\"]\nprotected_paths = []\n",
    );
    let (_, v) = env.check_json(&["--all"]);
    let found = violations(&v);
    assert!(
        found.iter().any(|t| t.contains("Docstring")),
        "repo value wins for scalars"
    );
    assert!(
        !found.iter().any(|t| t.contains("generated")),
        "lists are merged, so the global exclude stays"
    );
    assert!(
        !found.iter().any(|t| t.contains("scratch")),
        "and the repo exclude is added"
    );
    let o = pre(
        &env,
        "Write",
        &json!({"file_path": env.root().join("secrets/key.txt"), "content": "x"}),
        "s",
    );
    assert_eq!(
        o.status.code(),
        Some(2),
        "a repo config cannot drop protections set globally"
    );
    let o = pre(
        &env,
        "Write",
        &json!({"file_path": env.root().join(".ai-cant-comment.toml"), "content": "enabled = false\n"}),
        "s",
    );
    assert_eq!(o.status.code(), Some(2), "nor the default ones");

    write_abs(
        &env.home().join(".config/ai-cant-comment/config.toml"),
        "allow_docstrings = \"yes\"\n",
    );
    let o = env.run(&["check"]);
    assert_eq!(
        o.status.code(),
        Some(2),
        "a broken global config is an error, not a silent pass: {}",
        out(&o)
    );
    assert!(out(&o).contains("config.toml"));
}

#[test]
fn global_scope_turns_the_rule_off_or_on_per_repository() {
    let env = Env::new();
    env.git_init();
    env.write("a.py", "x = 1\n");
    env.commit_all("init");
    env.write("a.py", "x = 1  # mine\n");
    let gcfg = env.home().join(".config/ai-cant-comment/config.toml");

    write_abs(
        &gcfg,
        &format!("skip_repos = [\"{}\"]\n", env.root().display()),
    );
    assert_eq!(
        env.run(&["check"]).status.code(),
        Some(0),
        "skipped repository passes"
    );
    let w = json!({"file_path": env.root().join("b.py"), "content": "y = 2  # fine here\n"});
    assert_eq!(pre(&env, "Write", &w.clone(), "s").status.code(), Some(0));
    let ss = env.hook(
        "session-start",
        &json!({"session_id": "s", "cwd": env.root()}),
    );
    assert!(
        String::from_utf8_lossy(&ss.stdout).trim().is_empty(),
        "no rule is announced where it is off"
    );
    assert_eq!(
        pre(
            &env,
            "Bash",
            &json!({"command": "git commit --no-verify -m wip"}),
            "s"
        )
        .status
        .code(),
        Some(0),
        "other repos' hooks are not our business when off"
    );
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
    assert_eq!(
        pre(
            &env,
            "Write",
            &json!({"file_path": env.root().join(".ai-cant-comment.toml"), "content": "x"}),
            "s"
        )
        .status
        .code(),
        Some(2)
    );
    assert!(out(&env.run(&["doctor"])).contains("OFF here"));

    env.write(".ai-cant-comment.toml", "enabled = true\n");
    assert_eq!(
        env.run(&["check"]).status.code(),
        Some(1),
        "a repository can opt back in"
    );
    std::fs::remove_file(env.root().join(".ai-cant-comment.toml")).unwrap();

    write_abs(&gcfg, "only_repos = [\"~/work\"]\n");
    assert_eq!(
        env.run(&["check"]).status.code(),
        Some(0),
        "outside only_repos"
    );
    let work = env.home().join("work/app");
    std::fs::create_dir_all(&work).unwrap();
    assert!(env
        .git_cmd(&work)
        .args(["init", "-q"])
        .status()
        .unwrap()
        .success());
    write_abs(&work.join("m.py"), "z = 3  # inside\n");
    let o = env
        .cmd(&["check", "--all"])
        .current_dir(&work)
        .output()
        .unwrap();
    assert_eq!(
        o.status.code(),
        Some(1),
        "inside only_repos (with ~ expanded): {}",
        out(&o)
    );

    write_abs(&gcfg, "enabled = false\n");
    assert_eq!(env.run(&["check"]).status.code(), Some(0));
    env.write(".ai-cant-comment.toml", "enabled = true\n");
    assert_eq!(
        env.run(&["check"]).status.code(),
        Some(1),
        "opt-in model: off globally, on per repo"
    );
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
    assert!(out(&o).contains("core.hooksPath '~/.config/git/hooks'"));
    let files = all_files(&dot);
    assert!(files.contains(&dot.join(".config/ai-cant-comment/config.toml")));
    for h in [
        "pre-commit",
        "commit-msg",
        "pre-push",
        "post-checkout",
        "prepare-commit-msg",
    ] {
        let p = dot.join(".config/git/hooks").join(h);
        assert!(p.is_file(), "{h}");
        #[cfg(unix)]
        {
            assert_eq!(
                std::fs::metadata(&p).unwrap().permissions().mode() & 0o111,
                0o111,
                "{h} executable"
            );
        }
    }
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
    let (code, v) = env.check_json(&["--all", "dotfiles"]);
    assert_eq!(code, 0, "generated files carry no comments themselves: {v}");

    let chez = env.root().join("chez");
    std::fs::create_dir_all(chez.join("private_dot_claude")).unwrap();
    let o = env.run(&["dotfiles", "--layout", "chezmoi", chez.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "{}", out(&o));
    assert!(chez
        .join("dot_config/ai-cant-comment/config.toml")
        .is_file());
    assert!(chez
        .join("dot_config/git/hooks/executable_pre-commit")
        .is_file());
    assert!(
        chez.join("private_dot_claude/settings.json").is_file(),
        "reuses the existing private_ dir"
    );
    assert!(out(&o).contains("chezmoi apply"));

    let tmpl = env.root().join("chez2");
    write_abs(&tmpl.join("dot_claude/settings.json.tmpl"), "{}\n");
    let o = env.run(&[
        "dotfiles",
        "--layout",
        "chezmoi",
        "--no-git-hooks",
        tmpl.to_str().unwrap(),
    ]);
    assert!(out(&o).contains("add these hooks to it yourself"));
    assert!(
        !tmpl.join("dot_claude/settings.json").exists(),
        "a template is never shadowed by a plain file"
    );
    assert!(!tmpl.join("dot_config/git").exists());

    let o = env.run(&["print", "claude-settings"]);
    let v: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert!(v["hooks"]["PreToolUse"][0]["matcher"]
        .as_str()
        .unwrap()
        .contains("Edit"));
    assert!(
        String::from_utf8_lossy(&env.run(&["print", "git-hook"]).stdout).starts_with("#!/bin/sh\n")
    );
    let names = String::from_utf8_lossy(&env.run(&["print", "hook-names"]).stdout).into_owned();
    assert!(names.lines().any(|l| l == "pre-commit") && names.lines().count() > 20);
    assert!(
        String::from_utf8_lossy(&env.run(&["print", "global-config"]).stdout)
            .contains("skip_repos")
    );
}

#[test]
#[cfg(unix)]
fn global_git_hooks_check_every_repository_and_chain_its_own_hooks() {
    let env = Env::new();
    let dot = env.root().join("dotfiles");
    assert_eq!(
        env.run(&["dotfiles", "--no-claude", dot.to_str().unwrap()])
            .status
            .code(),
        Some(0)
    );
    symlink(
        &dot.join(".config/git/hooks"),
        &env.home().join(".config/git/hooks"),
    );
    std::fs::write(
        env.home().join(".gitconfig"),
        "[core]\n\thooksPath = ~/.config/git/hooks\n",
    )
    .unwrap();

    let repo = env.root().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let git = |args: &[&str], path: &str| {
        let mut c = env.git_cmd(&repo);
        c.args(args)
            .env("PATH", path)
            .env("AI_CANT_COMMENT_STATE_DIR", env.state.path())
            .env("CLAUDECODE", "1");
        c.output().unwrap()
    };
    let full_path = format!("{}:{}", bin_dir().display(), std::env::var("PATH").unwrap());
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["config", "user.email", "t@example.com"],
        &["config", "user.name", "t"],
        &["config", "commit.gpgsign", "false"],
    ] {
        assert!(git(args, &full_path).status.success());
    }
    let local_hooks = repo.join(".git/hooks");
    for (name, body) in [
        ("pre-commit", "echo pre >> .git/ran\n"),
        ("commit-msg", "echo msg:$(cat \"$1\") >> .git/ran\n"),
    ] {
        let p = local_hooks.join(name);
        write_abs(&p, &format!("#!/bin/sh\n{body}"));
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    write_abs(
        &repo.join("a.go"),
        "package a\n\n// Add adds two numbers.\nfunc Add(a, b int) int { return a + b }\n",
    );
    git(&["add", "-A"], &full_path);
    let o = git(&["commit", "-q", "-m", "add"], &full_path);
    assert!(
        !o.status.success(),
        "the global hook stops a comment in any repository"
    );
    assert!(out(&o).contains("Add adds two numbers"), "{}", out(&o));
    assert!(
        !repo.join(".git/ran").exists(),
        "the repository's own hooks do not run after a failure"
    );

    write_abs(
        &repo.join("a.go"),
        "package a\n\nfunc Add(a, b int) int { return a + b }\n",
    );
    git(&["add", "-A"], &full_path);
    let o = git(&["commit", "-q", "-m", "clean"], &full_path);
    assert!(o.status.success(), "{}", out(&o));
    let ran = std::fs::read_to_string(repo.join(".git/ran")).unwrap();
    assert_eq!(
        ran, "pre\nmsg:clean\n",
        "the repository's own pre-commit and commit-msg hooks still run"
    );

    write_abs(&repo.join("b.go"), "package a\n\nfunc B() {}\n");
    git(&["add", "-A"], &full_path);
    let bare = env.root().join("bare-path");
    std::fs::create_dir_all(&bare).unwrap();
    for tool in ["git", "sh"] {
        let found = std::env::split_paths(&std::env::var_os("PATH").unwrap())
            .map(|d| d.join(tool))
            .find(|p| p.is_file())
            .unwrap();
        symlink(&std::fs::canonicalize(found).unwrap(), &bare.join(tool));
    }
    let o = git(&["commit", "-q", "-m", "no tool"], bare.to_str().unwrap());
    assert!(
        !o.status.success(),
        "with ai-cant-comment missing the commit is stopped by default"
    );
    assert!(out(&o).contains("was not found"), "{}", out(&o));

    let doc = env
        .cmd(&["doctor"])
        .current_dir(&repo)
        .env("PATH", &full_path)
        .output()
        .unwrap();
    assert!(out(&doc).contains("global core.hooksPath"), "{}", out(&doc));
    assert!(
        out(&doc).contains("ok   git pre-commit runs ai-cant-comment"),
        "{}",
        out(&doc)
    );
}

#[test]
#[cfg(unix)]
fn global_files_and_their_dotfiles_sources_are_protected() {
    let env = Env::new();
    let home = env.home();
    let dot = env.root().join("dotfiles");
    write_abs(
        &dot.join("ai-cant-comment/.config/ai-cant-comment/config.toml"),
        "enabled = true\n",
    );
    write_abs(&dot.join("claude/.claude/settings.json"), "{}\n");
    write_abs(
        &dot.join("git/gitconfig.symlink"),
        "[user]\n\tname = me\n[core]\n\thooksPath = ~/hooks\n",
    );
    std::fs::create_dir_all(dot.join("hooks")).unwrap();
    symlink(
        &dot.join("ai-cant-comment/.config/ai-cant-comment"),
        &home.join(".config/ai-cant-comment"),
    );
    symlink(&dot.join("claude/.claude"), &home.join(".claude"));
    symlink(&dot.join("git/gitconfig.symlink"), &home.join(".gitconfig"));
    symlink(&dot.join("hooks"), &home.join("hooks"));
    assert!(env
        .git_cmd(&dot)
        .args(["init", "-q"])
        .status()
        .unwrap()
        .success());

    let write = |p: PathBuf, cwd: &Path| {
        env.hook("pre-tool-use", &json!({"session_id": "s", "cwd": cwd, "tool_name": "Write", "tool_input": {"file_path": p, "content": "x"}}))
    };
    for p in [
        home.join(".config/ai-cant-comment/config.toml"),
        dot.join("ai-cant-comment/.config/ai-cant-comment/config.toml"),
        home.join(".claude/settings.json"),
        dot.join("claude/.claude/settings.json"),
        home.join("hooks/pre-commit"),
        dot.join("hooks/pre-commit"),
        env.root()
            .join("chez/dot_config/ai-cant-comment/config.toml"),
        env.root()
            .join("chez/exact_dot_config/git/hooks/executable_pre-commit"),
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
            "{} must be protected from inside the dotfiles repo",
            p.display()
        );
    }
    assert_eq!(
        write(dot.join("zsh/.zshrc"), &dot).status.code(),
        Some(0),
        "the rest of the dotfiles stay editable"
    );

    let edit = |p: PathBuf, old: &str, new: &str| {
        env.hook("pre-tool-use", &json!({"session_id": "s", "cwd": env.root(), "tool_name": "Edit", "tool_input": {"file_path": p, "old_string": old, "new_string": new}}))
    };
    for p in [home.join(".gitconfig"), dot.join("git/gitconfig.symlink")] {
        assert_eq!(
            edit(p.clone(), "name = me", "name = you").status.code(),
            Some(0),
            "ordinary gitconfig edits pass"
        );
        assert_eq!(
            edit(p.clone(), "\thooksPath = ~/hooks\n", "").status.code(),
            Some(2),
            "{}: dropping hooksPath is blocked",
            p.display()
        );
        assert_eq!(
            edit(p.clone(), "[user]", "[include]\n\tpath = /tmp/evil\n[user]")
                .status
                .code(),
            Some(2),
            "adding an include is blocked"
        );
    }

    for cmd in [
        "sed -i 's/true/false/' ~/.config/ai-cant-comment/config.toml",
        "rm ~/.config/git/hooks/pre-commit",
        "git config --global --unset core.hooksPath",
        "git config --global include.path /tmp/x",
        "XDG_CONFIG_HOME=/tmp/x git commit -m x",
        "HOME=/tmp git commit -m x",
        "env -u HOME git commit -m x",
        "printf '' > dotfiles/dot_gitconfig",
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
fn init_skips_what_the_dotfiles_setup_already_covers() {
    let env = Env::new();
    env.git_init();
    let settings = env.run(&["print", "claude-settings"]);
    write_abs(
        &env.home().join(".claude/settings.json"),
        &String::from_utf8_lossy(&settings.stdout),
    );
    let hooks = env.home().join(".config/git/hooks");
    write_abs(
        &hooks.join("pre-commit"),
        &String::from_utf8_lossy(&env.run(&["print", "git-hook"]).stdout),
    );
    std::fs::write(
        env.home().join(".gitconfig"),
        "[core]\n\thooksPath = ~/.config/git/hooks\n",
    )
    .unwrap();

    let o = env.run(&["init"]);
    assert_eq!(o.status.code(), Some(0), "{}", out(&o));
    assert!(
        out(&o).contains("hooks already active for every project"),
        "{}",
        out(&o)
    );
    assert!(out(&o).contains("global hooks in"), "{}", out(&o));
    assert!(
        env.root().join(".ai-cant-comment.toml").exists(),
        "the repo config is still written, because CI reads it"
    );
    assert!(!env.root().join(".claude/settings.json").exists());
    assert!(!env.root().join(".git/hooks/pre-commit").exists());
    let doc = out(&env.run(&["doctor"]));
    for ev in ["PreToolUse", "UserPromptSubmit", "Stop", "ConfigChange"] {
        assert!(
            doc.contains(&format!("ok   Claude Code {ev} hook configured")),
            "{doc}"
        );
    }

    env.git(&["config", "--local", "core.hooksPath", ".husky/_"]);
    let doc = out(&env.run(&["doctor"]));
    assert!(doc.contains("replaces your global hooks"), "{doc}");
}

#[test]
fn an_agent_cannot_grant_itself_by_starting_another_agent() {
    let env = Env::new();
    env.git_init();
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
    env.git_init();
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
        "ai-cant-comment check --all",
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
fn doctor_reports_whether_the_sandbox_keeps_agent_shells_out_of_the_grant_store() {
    let env = Env::new();
    env.git_init();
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
