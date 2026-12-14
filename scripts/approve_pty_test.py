import os, pty, re, subprocess, sys, tempfile, time

BIN = os.path.abspath(sys.argv[1])
agent_vars = ("CLAUDECODE", "CLAUDE_CODE_CHILD_SESSION", "CLAUDE_CODE_ENTRYPOINT", "CURSOR_AGENT", "CODEX_SANDBOX", "CODEX_SANDBOX_NETWORK_DISABLED", "GEMINI_CLI", "AIDER_MODEL")
env = {k: v for k, v in os.environ.items() if k not in agent_vars}
repo = tempfile.mkdtemp()
env["AI_CANT_COMMENT_STATE_DIR"] = tempfile.mkdtemp()
run = lambda *a: subprocess.run(a, cwd=repo, check=True, capture_output=True, env=env)
run("git", "init", "-q", "-b", "main")
run("git", "config", "user.email", "t@e.x")
run("git", "config", "user.name", "t")
open(os.path.join(repo, "a.py"), "w").write("x = 1\n")
run("git", "add", "-A")
run("git", "commit", "-qm", "init")
open(os.path.join(repo, "a.py"), "w").write("x = 1  # why: the API is 1-based\n")


def drive(answer_fn):
    pid, fd = pty.fork()
    if pid == 0:
        os.chdir(repo)
        os.execve(BIN, [BIN, "approve"], env)
    buf = b""
    deadline = time.time() + 10
    while time.time() < deadline:
        try:
            chunk = os.read(fd, 4096)
        except OSError:
            break
        if not chunk:
            break
        buf += chunk
        m = re.search(rb"type ([A-Z0-9]{4}) and press Enter", buf)
        if m:
            os.write(fd, answer_fn(m.group(1).decode()).encode() + b"\n")
            break
    rest = b""
    while True:
        try:
            c = os.read(fd, 4096)
        except OSError:
            break
        if not c:
            break
        rest += c
    _, status = os.waitpid(pid, 0)
    return os.waitstatus_to_exitcode(status), (buf + rest).decode(errors="replace")


code, out = drive(lambda c: "WRONG")
assert code == 1, (code, out)
assert not os.path.exists(os.path.join(repo, ".ai-cant-comment-approved")), "wrong code must not approve"
code, out = drive(lambda c: c)
assert code == 0, (code, out)
ledger = open(os.path.join(repo, ".ai-cant-comment-approved")).read()
assert "a.py" in ledger, ledger
r = subprocess.run([BIN, "check"], cwd=repo, env=env, capture_output=True)
assert r.returncode == 0, r
print("approve pty test: ok (wrong code rejected, right code approved, check passes)")
