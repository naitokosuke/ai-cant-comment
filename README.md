# ai-cant-comment

A CLI that **mechanically** stops AI coding agents from adding code comments.
A comment gets in only when a human explicitly allows it.

Tell an agent "don't write comments" and it will happily ignore you. So ai-cant-comment doesn't ask. It enforces.

```
$ the agent tries an Edit that adds "# Calculate the total price of all items"

BLOCKED by ai-cant-comment: this Edit on cart.py adds 1 new comment(s). ...
  cart.py:2:5  # Calculate the total price of all items
What to do: redo the change WITHOUT these comments. ...
```

- A single Rust binary of about 1.9 MB with no runtime dependencies (it only calls `git`). Each language has its own small lexer, so `//` or `#` inside strings like `"http://..."`, regexes or heredocs is never mistaken for a comment.
- Only comments **added by the change** count. Existing comments, moved code and renamed files are left alone.
- Tool directives such as `# noqa`, `// eslint-disable-next-line`, `//go:build` and shebangs pass by default.
- 22 languages are supported (see the list at the end).

## Four layers

| Layer | When | What it stops | Agents covered |
| :- | :- | :- | :- |
| 1. Claude Code `PreToolUse` | **Before** a file is written | Comments added by Write / Edit / MultiEdit / NotebookEdit / MCP writes, and agent operations that touch the config, the ledger or the hooks | Claude Code |
| 2. Claude Code `Stop` | End of a turn | Comments written through the shell (`cat > file` and the like). If any are found, the turn doesn't end and the agent has to remove them | Claude Code |
| 3. git pre-commit | Commit | Comments added by the staged changes | All (Cursor, Codex, Copilot, humans) |
| 4. CI (GitHub Action) | Pull request | Comments added since the base branch | All. The last line of defence, even after a local `--no-verify` |

In addition, a Claude Code `ConfigChange` hook refuses to reload settings that remove the hooks or set `disableAllHooks`, and a `SessionStart` hook tells the agent the rule up front (which saves wasted rewrites).

## Only a human can allow a comment

This is the core of the design. Inline markers like `// allow-comment` are deliberately not supported, because the agent could write them itself.

### 1. Put a grant token in your prompt (Claude Code)

```
Leave a comment on this function explaining why tax is included [[allow-comments]]
Allow docs only [[allow-comments: src/parser/**, README.md]]
```

- The `UserPromptSubmit` hook **only runs when a human submits a prompt**. An agent can't trigger it from its own output or tool calls.
- **An agent can't grant itself by starting another agent.** A nested `claude -p "[[allow-comments]] ..."` launched from the agent's shell gets a prompt the agent wrote, so the hook refuses the token (and blocks that prompt) when the Claude Code session it runs in did not come from you. It looks at two things: whether the `claude` process was started from a command an agent ran (Claude Code [sets `CLAUDE_CODE_CHILD_SESSION`](https://code.claude.com/docs/en/env-vars) in the commands it runs, and markers such as `CODEX_SANDBOX` and `GEMINI_CLI` show the same for other agents), and whether another agent (`claude`, `codex`, `gemini`, `cursor-agent`, `aider`, `opencode`, ...) is among its parent processes. A shell that runs an agent's script counts as that agent. If the hook can't read the process that started it, or the environment that process was started with, it refuses the token rather than guess. A session you start in a terminal, an IDE or the desktop app, or one served by `claude remote-control`, is yours. The shell guard also refuses commands that start agent CLIs in the first place.
- A grant lasts **for that turn only**. If the next prompt has no token, the grant is revoked automatically. It also expires after 120 minutes.
- Grants are keyed by session ID, so they never leak into another session.
- Tokens inside pasted text (the part Claude Code wraps in `<pasted_content>`) are ignored, so a token hidden in someone else's document can't open the gate.
- Comments written while a grant is active are recorded by the hook itself in the approval ledger `.ai-cant-comment-approved`, so pre-commit and CI accept them too.

### 2. Run `ai-cant-comment approve` in a terminal (for comments you wrote yourself in an editor, for example)

```
$ ai-cant-comment approve --staged
a.py:3:9: line comment not allowed: # why: upstream API is 1-based
To approve these comments, type K7QM and press Enter:
```

- Every run asks for a random 4-character code typed on `/dev/tty`. It refuses when there is no `/dev/tty` (an agent's shell, for instance) or when agent environment variables such as `CLAUDECODE` are set.
- The pre-commit hook that `init` installs runs with `--interactive`, so when a human commits from a terminal they can approve on the spot (the ledger is then staged automatically).

### 3. In CI, a human reviews the ledger diff

- CI shows ledger-approved comments on the pull request as `::notice` annotations, so reviewers see exactly what was approved, line by line.
- Put `/.ai-cant-comment-approved` and `/.ai-cant-comment.toml` in `.github/CODEOWNERS` and require code owner review in branch protection. Then an agent can't forge an approval **on the server side**.

```
/.ai-cant-comment-approved @your-name
/.ai-cant-comment.toml     @your-name
```

### Why the usual escape hatches don't work

| Escape hatch | How it's closed |
| :- | :- |
| Write an inline "allow" marker | There is no marker mechanism |
| Edit `.ai-cant-comment.toml` or the ledger | Write/Edit is refused, and so are shell operations on them. In CI, CODEOWNERS |
| Remove the hooks from `.claude/settings.json` | Write/Edit and shell operations are refused. If they're removed anyway, `ConfigChange` refuses the reload |
| `git commit --no-verify` / `-n`, `core.hooksPath`, `SKIP=`, `HUSKY=0` | Refused as shell operations. CI still catches it |
| Write files directly from the shell | The `Stop` hook checks the diff at the end of the turn |
| A nested `claude --bare` or `--settings '{"disableAllHooks":true}'` | Refused as shell operations |
| Start another agent with a grant in its prompt (`claude -p "$TOKEN ..."`, even with the token built in the shell) | Starting `claude`, `codex`, `gemini` and similar CLIs is refused as a shell operation (`--version` and `--help` are fine). If one starts anyway, its session's grant is refused (see above) |
| Feed the hook a forged prompt (`ai-cant-comment hook claude user-prompt-submit`) | Refused as a shell operation |
| Run `ai-cant-comment approve` | Refused as a shell operation, and it needs a TTY and a random code anyway |
| Forge the grant file (`~/.local/state/ai-cant-comment`) | Refused as a shell operation, and refused by the OS under Claude Code's Bash sandbox (see "Grants and sandboxes") |
| Rewrite the global config (`~/.config/ai-cant-comment`) or the global git hooks | Write/Edit and shell operations are refused, including symlink targets (the files in your dotfiles) and chezmoi sources (`dot_config/...`) |
| Drop `core.hooksPath` from `~/.gitconfig`, or pull in another config with `[include]` | Only Edits that change those lines are refused (name or alias changes go through). `git config --global` changes to them are refused too |
| Commit with a different `HOME=` / `XDG_CONFIG_HOME=` / `GIT_CONFIG_GLOBAL=` | Refused as shell operations |
| Delete or replace the `ai-cant-comment` binary | `rm` / `mv` / `cargo uninstall` are refused, and the git hooks stop the commit when the binary is missing |

## Installation

### Nix (flake)

```sh
nix profile install github:naitokosuke/ai-cant-comment
```

For home-manager, see [home-manager](#home-manager) below. The flake provides a package, an overlay (`overlays.default`) and a home-manager module (`homeManagerModules.default`).

### cargo

Requires a Rust toolchain (`cargo`).

```sh
cargo install --locked --git https://github.com/naitokosuke/ai-cant-comment
```

It is installed as `~/.cargo/bin/ai-cant-comment`. In a dotfiles bootstrap script, this line installs it only when it is missing:

```sh
command -v ai-cant-comment >/dev/null 2>&1 || cargo install --locked --git https://github.com/naitokosuke/ai-cant-comment
```

### Footprint

| | Size | `--version` | One Claude Code `PreToolUse` | `check --staged` |
| :- | -: | -: | -: | -: |
| ai-cant-comment | ~1.9 MB | ~1.6 ms | ~8 ms | ~14 ms |

Almost all of the `PreToolUse` time is process start-up plus a single `git config` call (measured on Linux x86_64). Compared with the first version, which used tree-sitter (35 MB), the binary is 95% smaller and `check --all` over a large tree is about 7 times faster.

## Setup

Run this at the root of the repository you want to protect.

```sh
ai-cant-comment init          # .ai-cant-comment.toml, hooks in .claude/settings.json, .git/hooks/pre-commit
ai-cant-comment init --github # also .github/workflows/ai-cant-comment.yml
ai-cant-comment doctor        # check that every layer is wired up
```

`init` adds its hooks to an existing `.claude/settings.json` without clobbering it, and running it again changes nothing.

### Claude Code (`.claude/settings.json`)

`init --claude` adds the following.

```json
{
  "hooks": {
    "PreToolUse": [{ "matcher": "Write|Edit|MultiEdit|NotebookEdit|Bash|PowerShell|Monitor|mcp__.*",
                     "hooks": [{ "type": "command", "command": "ai-cant-comment hook claude pre-tool-use", "timeout": 30 }] }],
    "UserPromptSubmit": [{ "hooks": [{ "type": "command", "command": "ai-cant-comment hook claude user-prompt-submit", "timeout": 30 }] }],
    "Stop":          [{ "hooks": [{ "type": "command", "command": "ai-cant-comment hook claude stop", "timeout": 30 }] }],
    "ConfigChange":  [{ "hooks": [{ "type": "command", "command": "ai-cant-comment hook claude config-change", "timeout": 30 }] }],
    "SessionStart":  [{ "hooks": [{ "type": "command", "command": "ai-cant-comment hook claude session-start", "timeout": 30 }] }]
  }
}
```

To cover every project, use `ai-cant-comment init --claude --user` (`~/.claude/settings.json`).

### Strongest setup: managed settings (optional)

```sh
sudo cp ~/.cargo/bin/ai-cant-comment /usr/local/bin/
sudo /usr/local/bin/ai-cant-comment init --managed
```

This puts the hooks in Claude Code's managed settings (`/etc/claude-code/managed-settings.d/ai-cant-comment.json` on Linux, `/Library/Application Support/ClaudeCode/managed-settings.d/ai-cant-comment.json` on macOS). They are owned by root, so an agent running as your user can't remove them, and `disableAllHooks` in user, project or local settings doesn't turn them off.

### git pre-commit

`init` creates `.git/hooks/pre-commit`. If one already exists, it prints the line to add instead:

```sh
ai-cant-comment check --staged --interactive || exit 1
```

With [pre-commit](https://pre-commit.com):

```yaml
repos:
  - repo: https://github.com/naitokosuke/ai-cant-comment
    rev: v0.1.0
    hooks:
      - id: ai-cant-comment
```

With lefthook or husky, just call `ai-cant-comment check --staged`.

### CI (GitHub Actions)

The repository doubles as a GitHub Action.

```yaml
name: ai-cant-comment
on: pull_request
jobs:
  ai-cant-comment:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
        with:
          fetch-depth: 0
      - uses: naitokosuke/ai-cant-comment@main
```

Pin a tag (for example `@v0.1.0`) instead of `@main` and the built binary is cached between runs. On other CI systems, run `ai-cant-comment check --base origin/main --format github` (or `--format json`). It exits with 1 when there are violations.

## Managing it from dotfiles

Everything that applies to all your repositories lives at fixed places under `$HOME`, so it fits straight into dotfiles. The generated files only contain the command name `ai-cant-comment`, never machine-specific absolute paths.

| Location | Contents | In dotfiles? |
| :- | :- | :- |
| `~/.config/ai-cant-comment/config.toml` | Settings shared by all repositories (under `$XDG_CONFIG_HOME` if set) | Yes |
| `~/.config/git/hooks/*` | git hooks that run in every repository (via `core.hooksPath`) | Yes |
| `~/.claude/settings.json` | Claude Code hooks (for every project) | Yes (merged with your existing settings) |
| `[core] hooksPath` in `~/.gitconfig` | The one line that turns the hooks above on | Yes |
| `~/.local/state/ai-cant-comment/` | Per-turn grants and the `Stop` hook baseline | No (under `$XDG_STATE_HOME`; per-machine scratch data) |
| `.ai-cant-comment.toml` / `.ai-cant-comment-approved` in each repository | Per-repository settings and the approval ledger | No (commit them to each repository; CI reads these) |

### Exporting

```sh
ai-cant-comment dotfiles ~/dotfiles/ai-cant-comment                # for stow, yadm, bare repos, home-manager (mirrors $HOME)
ai-cant-comment dotfiles --layout chezmoi ~/.local/share/chezmoi   # for chezmoi (dot_config/..., executable_...)
```

- Running it again gives the same result. Existing files are updated only if ai-cant-comment wrote them, so hand-written hooks and settings stay as they are (the kept ones are listed).
- `settings.json` keeps its existing contents (model, permissions and so on) and only gains the hooks. If chezmoi manages it through `settings.json.tmpl` or a `modify_` script, nothing is overwritten and the JSON to add is printed instead.
- The git hooks are written for all standard hook names (23 of them, such as `pre-commit`, `commit-msg` and `pre-push`). Once `core.hooksPath` is set, git stops reading each repository's `.git/hooks`, so every hook relays: for `pre-commit`, ai-cant-comment checks first, then the repository's own hook of the same name runs if there is one. Your existing pre-commit and commit-msg hooks keep working.
- By default a hook stops the commit when it can't find `ai-cant-comment`, so an agent can't escape by deleting the binary. If your setup unpacks dotfiles before installing tools on a new machine, export with `--if-missing warn` to only warn.
- To get one file at a time on stdout, use `ai-cant-comment print claude-settings`, `ai-cant-comment print git-hook` or `ai-cant-comment print global-config`.

After exporting, add one line to your gitconfig (put it in the gitconfig in your dotfiles and every machine gets it). git expands `~` itself, so no per-machine path is needed.

```ini
[core]
	hooksPath = ~/.config/git/hooks
```

### GNU Stow

```sh
cd ~/dotfiles
ai-cant-comment dotfiles ai-cant-comment          # ai-cant-comment/.config/..., ai-cant-comment/.claude/settings.json
stow -t ~ ai-cant-comment
```

If another package already manages `~/.claude/settings.json`, point the export at that package's directory (for example `ai-cant-comment dotfiles claude --no-git-hooks`).

### chezmoi

```sh
ai-cant-comment dotfiles --layout chezmoi "$(chezmoi source-path)"
chezmoi apply
```

If a directory with attributes such as `private_dot_claude` already exists, the files go there.

### home-manager

Add the flake input and import the module.

```nix
# flake.nix
inputs.ai-cant-comment.url = "github:naitokosuke/ai-cant-comment";
inputs.ai-cant-comment.inputs.nixpkgs.follows = "nixpkgs";

# home-manager sharedModules (or modules)
inputs.ai-cant-comment.homeManagerModules.default
```

```nix
# ai-cant-comment.nix
{
  programs.ai-cant-comment = {
    enable = true;
    settings.skip_repos = [ "~/src/github.com/me/dotfiles" ];
  };
}
```

`enable = true` sets up the following.

| Option | Default | What it does |
| :- | :- | :- |
| `package` | This flake's package | The ai-cant-comment to use |
| `settings` | `{ }` | Written to `~/.config/ai-cant-comment/config.toml` (nothing is written when empty) |
| `gitHooks.enable` | `true` | Adds 23 hooks to `programs.git.hooks` (which sets `core.hooksPath`). Each hook also relays to the repository's own hook of the same name |
| `claudeCode.enable` | `programs.claude-code.enable` | Adds the 5 hooks to `programs.claude-code.settings.hooks`, merged with any hooks you already have |

The hook commands are absolute Nix store paths, so they work even where `PATH` differs, as in GUI git clients. `programs.git.hooks` and `programs.claude-code` are Home Manager 25.11+ options. Keep the ai-cant-comment configuration in a file named `ai-cant-comment.nix` and that file is protected from agents too.

### Turning it on or off per repository

The global pre-commit reacts to comments you type by hand as well, not only to the agent's (when you commit from a terminal you can approve on the spot with the code). To enable it only for work repositories, or to keep it out of open-source ones, set the scope in the global config.

```toml
# ~/.config/ai-cant-comment/config.toml
only_repos = ["~/work/**"]                 # only repositories matching these
skip_repos = ["~/src/github.com/oss/**"]   # never repositories matching these
```

You can also opt in instead: put `enabled = false` in the global config and `enabled = true` in the `.ai-cant-comment.toml` of the repositories that want it. A repository's `enabled` takes precedence over the global scope.

In a disabled repository, comment checks, escape-hatch checks such as `--no-verify` and the notice to Claude all stop. Protection of the global config, the hooks and the Claude settings themselves continues even inside a disabled repository, so the global switch can't be flipped from there.

### Grants and sandboxes

Claude Code [runs command hooks outside its Bash sandbox](https://code.claude.com/docs/en/sandbox-reference#what-runs-outside-the-sandbox), and runs Bash commands, and every program they start, inside it. A `claude` that the agent starts from its shell, and that session's hooks, are therefore sandboxed too. With this in `~/.claude/settings.json`:

```json
{
  "sandbox": {
    "enabled": true,
    "allowUnsandboxedCommands": false,
    "filesystem": { "denyWrite": ["~/.local/state/ai-cant-comment"] }
  }
}
```

the operating system refuses every write to the grant store that comes from the agent's shell, however the command is disguised, while the hook of your own session still records your grants. `allowUnsandboxedCommands: false` stops Claude from retrying a refused command outside the sandbox. The home-manager module adds the `denyWrite` entry; turning the sandbox on is up to you. `ai-cant-comment doctor` shows whether the grant store is protected this way.

If you instead wrap the whole `claude` process in a sandbox of your own (for example `sandbox-exec` with a Seatbelt profile), the hooks run inside that sandbox as well. The grant store then has to be writable for grants to work, and the agent's shell can write it too: inside such a wrapper there is no OS boundary between the hook and the agent, and only the shell guard and the checks above stand in the way.

### Caveats

- If a repository sets its own `core.hooksPath` (husky sets `.husky/_`), the global hooks aren't used there. `ai-cant-comment doctor` warns about it; add `ai-cant-comment check --staged --interactive` to `.husky/pre-commit` in that case. CI checks are unaffected.
- CI doesn't read your `~/.config`. Settings that should apply in CI too (such as allowing docstrings) belong in the repository's `.ai-cant-comment.toml`.
- Running `ai-cant-comment init` after setting up dotfiles detects the user-level Claude Code hooks and the global git hooks and skips adding duplicates to the repository (it still creates `.ai-cant-comment.toml` for CI).

## Configuration (`~/.config/ai-cant-comment/config.toml` and `.ai-cant-comment.toml`)

Settings are layered: defaults, then global (`~/.config/ai-cant-comment/config.toml`), then the repository (`.ai-cant-comment.toml`).

- For booleans, strings, numbers and `include`, the later (repository) value wins.
- `exclude`, `allow_patterns`, `disable_pragmas`, `protected_paths`, `only_repos` and `skip_repos` are combined. A repository can't remove global or default protections.
- `[languages]` is merged key by key; the repository wins on the same key.
- Malformed files and unknown keys are errors, so it never silently falls back to defaults.

Every key is optional. The defaults are:

```toml
enabled = true                    # false disables it (the repository's value wins)
only_repos = []                   # global only; empty means every repository; ~ is expanded
skip_repos = []
allow_doc_comments = false        # forbid /// and /** */ too (true allows them)
allow_docstrings = false          # forbid Python docstrings too
grant_token = "allow-comments"    # the word inside [[allow-comments]]
grant_ttl_minutes = 120
exclude = ["**/node_modules/**", "**/vendor/**", "**/dist/**", "**/*.min.js", ...]
include = []                      # empty means every file
allow_patterns = ['^TICKET-\d+$'] # extra regexes for comment text that may pass
disable_pragmas = ["copyright"]   # turn off individual default directives
default_pragmas = true
guard_shell = true                # escape-hatch checks on shell commands
protected_paths = [".ai-cant-comment.toml", ".ai-cant-comment-approved", "**/.claude/settings.json", ".git/**", ...]

[languages]
".envrc" = "bash"                 # map an extension or file name to a language
```

`.ai-cant-comment.toml` and the global `config.toml` themselves are not checked, so humans can explain their settings there.

### Directives allowed by default

Shebangs (line 1), encoding declarations, Copyright / SPDX headers, `eslint-*`, `prettier-ignore`, `biome-ignore`, `@ts-expect-error` / `@ts-ignore`, `/// <reference>`, `istanbul|c8|v8 ignore`, `webpackChunkName`, `#__PURE__`, `@jsx`, `@flow`, `sourceMappingURL`, `noqa`, `type: ignore`, `pyright:` / `mypy:` / `pylint:` / `ruff:`, `fmt: off`, `pragma: no cover`, Go directives such as `go:build`, `Code generated ... DO NOT EDIT`, `nolint`, `nosec`, `NOSONAR`, `rubocop:`, `frozen_string_literal:`, `shellcheck`, `clang-format off`, `NOLINT`, `swiftlint:`, `ktlint-disable`, `phpcs:`, `@phpstan-ignore`, `cspell:`, `yaml-language-server:`, `tflint-ignore:` and more. The full list is `default_pragmas` in `src/config.rs`.

## Commands

| Command | What it does |
| :- | :- |
| `ai-cant-comment check` | Report comments added in the working tree since HEAD (the default; untracked files included) |
| `ai-cant-comment check --staged` | Staged changes (for pre-commit) |
| `ai-cant-comment check --base origin/main` | Changes since the merge base (for CI) |
| `ai-cant-comment check --all [PATH...]` | List every comment, ignoring history (for audits) |
| `--format text\|json\|github` / `-v` | Output format. `-v` also shows allowed comments and why |
| `ai-cant-comment fix [--dry-run]` | Delete added comments (to clean up after Cursor and the like). A function whose body was only a docstring gets `pass` |
| `ai-cant-comment approve [--staged]` | Humans only. Records approvals in the ledger after you type the code |
| `ai-cant-comment init [...]` / `doctor` / `langs` | Setup, wiring check (also shows the global config, whether it is enabled and where the hooks are), supported languages |
| `ai-cant-comment dotfiles DIR [--layout home\|chezmoi]` | Export the global config, global git hooks and Claude Code user settings into dotfiles |
| `ai-cant-comment print claude-settings\|git-hook\|global-config` | Print each of those files to stdout (for Nix or templates) |
| `ai-cant-comment hook claude <event>` | Entry point for Claude Code hooks (reads JSON on stdin) |

Exit codes: 0 = clean, 1 = comments that aren't allowed, 2 = error (hooks block on it).

## How it works

1. The content before and after the change goes through a per-language lexer that extracts comments (and, for Python, strings that open a statement, i.e. docstrings). It builds no syntax tree. It only has to skip strings, regexes, template holes and heredocs correctly, so it works on half-written files with broken syntax too.
2. The multisets of whitespace-normalized comment texts before and after are compared, and only the additions count. Moving code, renaming files and deleting comments never trigger it. Rewording an existing comment counts as a new comment, so agents can't "update" comments into essays.
3. Each added comment is checked against directives, `allow_patterns` in the config, ledger approvals (path plus a hash of the text) and the current turn's grant, in that order. Anything left is a violation.

For a Claude Code Edit, the edit is applied to the content on disk and the predicted result is compared, so the check runs before anything is written. An Edit to a 5,300-line file takes about 0.06 s.

## Tests

```sh
cargo test --release                                                # 33 tests
python3 scripts/approve_pty_test.py target/release/ai-cant-comment # approve through a pseudo-terminal
```

What they cover: detection in 22 languages (no false hits on tricky symbols inside strings, regexes, raw strings, template strings, f-strings, heredocs and JSX, including 21 hard cases), docstring and doc comment settings, directives, the staged / worktree / base modes, moves and renames, rewording existing comments, the ledger and CI notices, blocking Write / Edit / MultiEdit / NotebookEdit, protected files and 12 kinds of shell escape hatches, grants limited to the turn, the session and paths, grant expiry, ignoring tokens in pasted text, catching shell writes in the `Stop` hook without looping forever, `approve` requiring a TTY, the output of `fix`, merging and idempotency of `init`, a real `git commit` being stopped by pre-commit, refusing `ConfigChange`, refusing grants in a session started by another agent (by its parent processes and by the environment it was started with) while accepting them in one a person started, the shell guard against starting agent CLIs (including the token-built-in-the-shell case), and `doctor` reporting whether the Bash sandbox protects the grant store.

Six of them are about dotfiles: how global and repository settings layer (protections can't be removed from a repository, broken config is an error), scoping with `skip_repos` / `only_repos` / `enabled`, `dotfiles` exports being idempotent and free of machine-specific paths (both layouts, templates never overwritten), a real `git commit` being stopped by symlinked global hooks while the repository's own pre-commit and commit-msg still run, commits stopping when the binary is missing, protection of the global config, the Claude settings, the hooks and their symlink targets or chezmoi sources, protection of `hooksPath` and `[include]` in gitconfig, 14 kinds of shell escape hatches, and `init` detecting dotfiles-managed settings to avoid duplicates.

The Nix flake also checks that the hook definitions in `nix/generated.nix` match what the CLI prints (`nix flake check`).

## Development

Every tool needed to build, lint and test is pinned by the flake, so contributors get the same versions as CI:

```sh
nix develop
```

The shell provides Rust (`cargo`, `rustc`, `clippy`, `rustfmt`, `rust-analyzer` and the standard library source), Python for `scripts/approve_pty_test.py`, `git` and `nixfmt`. They come from the nixpkgs revision in `flake.lock`, which is also what `nix flake check` and CI build with. The nixpkgs manual recommends its own `rustc` and `cargo` for stable Rust and community overlays only for beta or nightly, so there is no Rust overlay or `rust-toolchain.toml`. Updating `flake.lock` (`nix flake update`) is how the toolchain is upgraded.

If you also use rustup, keep `~/.cargo/bin` on your `PATH` (rustup's installer does this). Cargo looks for `cargo clippy` and `cargo fmt` in `$CARGO_HOME/bin` before `$PATH` unless that directory is on `$PATH` ([The Cargo Book](https://doc.rust-lang.org/cargo/reference/external-tools.html)). With it on `$PATH`, `nix develop` puts the pinned tools in front, and they are the ones that run.

These are the commands CI runs:

```sh
cargo fmt --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
python3 scripts/approve_pty_test.py target/debug/ai-cant-comment
nixfmt --check flake.nix nix/*.nix
nix flake check
```

## Code quality

The code is held to strict, machine-checked rules:

- **Lints:** Clippy's `all` and `pedantic` groups are errors, plus a set of `restriction` lints (no `unwrap`, `expect`, `panic!`, `todo!` or `dbg!` outside tests; every `allow` needs a reason). `unsafe` code is denied everywhere except the small macOS-only module that calls `sysctl`, which states why. The full list is the `[lints]` table in `Cargo.toml`. The one exception is `struct_excessive_bools`, because two structs mirror on/off settings from the config file and the command line.
- **Formatting:** `rustfmt` (`rustfmt.toml`) and `nixfmt` for the Nix files.
- **CI** (`.github/workflows/ci.yml`): the commands above inside `nix develop`, `nix flake check`, and on pull requests ai-cant-comment itself, checking the changes against the base branch.
- **Nix:** `nix flake check` builds the package and runs its tests, Clippy, `rustfmt --check`, `nixfmt --check`, the pseudo-terminal test, and checks that the development shell builds.

## Prior art

- **ESLint `no-warning-comments` / `no-inline-comments`, Ruff `ERA001`** and similar rules: they catch some patterns in one language each, can't tell whether a comment is new, and have no human-only way to allow one.
- **oh-my-opencode's comment-checker**: warns after a write about comments that look like slop and has the agent fix them. Deciding what counts as slop is partly left to the agent, and there is no grant mechanism.
- **commentwall**: limits long comment blocks in Python by line count.

These descriptions are based on each project's public documentation, not on reading their source.

ai-cant-comment leaves detection to a small lexer and focuses on the policy (forbidden by default, allowed only by a human) and on making sure an agent can't forge that permission.

## Limitations

- **The agent runs as the same OS user as you.** Without an OS boundary, a shell can in principle defeat any local mechanism on purpose: writing the grant file through obfuscated code, or starting another agent from a detached process with a cleaned environment, which hides it from the parent-process check. The shell guard is pattern-based and not complete. What this tool reliably stops is the everyday behaviour of ignoring instructions and writing comments anyway, including the nested-agent trick. To stop deliberate evasion of the grant store as well, use Claude Code's Bash sandbox as described in "Grants and sandboxes", and `init --managed` for the hooks themselves.
- The lexers are hand-written. Compared with the earlier tree-sitter version on 11 open-source repositories and the Go standard library (about 16,000 files and 462,000 comments), 99.95% of results matched, and every difference was an error in the tree-sitter version (mostly comments it missed after a parse error). Unusual syntax may still be missed.
- The hooks have been tried in live Claude Code sessions on macOS (a comment-adding Write blocked, a grant letting it through, pre-commit stopping a commit) and on Linux (a nested `claude -p` with a grant built in the shell refused, Claude Code 2.1.346). The automated tests feed JSON of the documented shape. The first time, run `ai-cant-comment doctor`, then ask the agent to write a comment and check that it is stopped.
- The parent-process check reads `/proc` on Linux and asks the kernel through `sysctl` on macOS. It runs no program, so nothing placed on `PATH` can answer for it, and it also works inside Nix's macOS build sandbox, where `ps` can't run. macOS hides the environment of Apple's own programs (such as `/bin/sh`) from other processes, so a session whose `claude` is started by one of them directly, rather than by `claude`, `node` or another agent binary, is refused. On other systems it can't read processes, so grants are refused there. A session started by another Claude Code process that isn't `claude remote-control` (for example a background session it spawns) is treated as not yours, so grants don't work there.
- If a comment with the same text already exists in the file, adding another copy isn't counted as new (a second `// TODO`, for example).
- Embedded languages aren't analysed: `<script>` / `<style>` inside HTML, Vue and Svelte files, code blocks in Markdown. Markdown itself isn't checked.
- Files in unsupported languages (extensions) aren't checked. Map them to a supported language with `[languages]`, or audit with `--all`.
- `approve` and the interactive pre-commit use `/dev/tty`, so they don't work on native Windows (WSL works).
- `init --managed` needs root. Its settings merge is covered by the automated tests, but it hasn't been tried on a real macOS or Linux machine.
- Through dotfiles, only the places ai-cant-comment knows about are protected: `~/.config/ai-cant-comment`, the configured `core.hooksPath` such as `~/.config/git/hooks`, `~/.claude/settings*.json`, the relevant gitconfig lines, chezmoi's `dot_config/...` and `ai-cant-comment.nix`. Removing links with `stow -D`, adding entries to `.chezmoiignore` or deleting the settings from a differently named Nix file can't be prevented. CI is the last line of defence.
- GUI git clients sometimes don't have `~/.cargo/bin` in `PATH`. The global hooks then stop the commit because ai-cant-comment can't be found. Add it to the client's `PATH`, or export with `--if-missing warn`. (The home-manager module uses absolute store paths, so this doesn't apply there.)
- The global hooks also relay frequently called hooks such as `reference-transaction`, so each call runs `sh` and one `git rev-parse` (a few milliseconds).
- The `Stop` hook only works in git repositories. Its baseline is the diff at the time the prompt was submitted, so comments a human types in an editor during that turn are caught too (approve them with `approve`).

## Supported languages

Bash, C, C#, C++, CSS, Go, HCL (Terraform), HTML, Java, JavaScript (JSX), Kotlin, Lua, PHP, Python, Ruby, Rust, Scala, Swift, TOML, TypeScript, TSX and YAML. Scripts without an extension are detected from their shebang. `ai-cant-comment langs` lists the extensions.

## License

MIT
