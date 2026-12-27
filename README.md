# ai-cant-comment

A CLI that **mechanically** stops AI coding agents from adding code comments on your machine.
A comment gets in only when you explicitly allow it.

Tell an agent "don't write comments" and it will happily ignore you. So ai-cant-comment doesn't ask. It enforces.

```
$ the agent tries an Edit that adds "# Calculate the total price of all items"

BLOCKED by ai-cant-comment: this Edit on cart.py adds 1 new comment(s). ...
  cart.py:2:5  # Calculate the total price of all items
What to do: redo the change WITHOUT these comments. ...
```

- It is a personal tool. It runs as [Claude Code hooks](https://code.claude.com/docs/en/hooks) in your user settings, so it applies to every project you open, without adding anything to the projects themselves: no config file, no git hook, no CI job. It doesn't need git: it works in a directory that isn't a repository and on a machine without git. Where there is a repository, it only reads the history to tell the agent's comments from ones that git brought in.
- A single Rust binary of about 1.8 MB with no runtime dependencies. Each language has its own small lexer, so `//` or `#` inside strings like `"http://..."`, regexes or heredocs is never mistaken for a comment.
- Only comments **added by the agent** count. Existing comments, moved code, moved files and comments that git brings in from existing commits (clone, switch, merge, ...) are left alone.
- Tool directives such as `# noqa`, `// eslint-disable-next-line`, `//go:build` and shebangs pass by default.
- 22 languages are supported (see the list at the end).

## What it checks, and when

| Hook | When | What it stops |
| :- | :- | :- |
| `PreToolUse` | **Before** a file is written | Comments added by Write / Edit / MultiEdit / NotebookEdit / MCP writes, and shell commands that would switch the rule off (see below) |
| `Stop` | End of each turn | Comments written through the shell (`cat > file`, `sed -i`, a script). If any are found, the turn doesn't end and the agent has to remove them |
| `UserPromptSubmit` | You send a prompt | Reads your grant token, if any, and records where the turn starts for the `Stop` check |
| `ConfigChange` | Settings are reloaded | Refuses settings that remove the hooks or set `disableAllHooks` |
| `SessionStart` | A session starts | Tells the agent the rule up front, which saves wasted rewrites |

Edits you make yourself in an editor are never checked. Nothing runs when you commit.

### Files git ignores

Files that git ignores are not checked, by any hook or by `check`, the way ripgrep and most linters skip them. Dependency sources that a package manager downloads into the project (for example a project-local `CARGO_HOME`) and build output come with comments of their own, and they are not the agent's work. The rules are read the way git reads them, without running `git`, by ripgrep's [`ignore`](https://docs.rs/ignore) crate:

- `.gitignore` in the project, in its subdirectories and in its parent directories up to the root of the repository
- `.git/info/exclude`, also from a linked worktree
- the global excludes file: `core.excludesFile` in git's global or system config, or `~/.config/git/ignore` (`$XDG_CONFIG_HOME/git/ignore`) when it isn't set

Outside a git repository nothing counts as ignored. A rule that can't be read is skipped and the others still apply. A path you give to `check` by name is checked even if git ignores it, and protected files stay protected either way. Set `respect_gitignore = false` to check ignored files too.

### How the `Stop` check works

When you send a prompt, the `UserPromptSubmit` hook walks the project directory (`CLAUDE_PROJECT_DIR`, or the session's working directory) and records, for every source file, its size, its modification time in nanoseconds and the hashes of the comments it already has. This is the same stat-cache technique git's index and `make` use to notice changed files without reading them. The record goes to `~/.local/state/ai-cant-comment/snapshots/<session>.json`, and files whose size and time haven't changed since the last turn are reused instead of read again.

At the end of the turn the `Stop` hook walks the directory again and reads only the files that are new or whose size or time changed. Comments in them that weren't in the record count as new; comments that only moved, even to another file, don't. Directories in `exclude` (such as `node_modules`, `target` and `.git`) are skipped, as are files git ignores, symlinks and files over `max_file_bytes`.

When that leaves comments unexplained and the file is in a git repository, the hook asks git where they came from. A comment isn't new if a commit that wasn't made here during the turn already has it in that file, so nothing is reported after a `git clone`, `switch`, `merge`, `pull`, `rebase`, `cherry-pick` or `revert`. Commits made here during the turn don't count, so the agent can't pass by committing its own comment, amending it into an older commit, or pulling it back after a squash merge. Git's reflog tells the two apart: it records commits made in the repository separately from moves to commits that already exist. Only objects, refs and reflogs are read, in a way that runs nothing the repository's config names and fetches nothing. Without `git` on `PATH`, or without a reflog, the turn's own record decides alone. The same goes when git needs more than 10 seconds.

Measured on Linux x86_64: the first prompt in a tree of 4,500 files takes about 0.7 s of CPU, later prompts about 60 ms, and the `Stop` check about 45 ms. Asking git adds 0.2 to 0.5 s in a repository with 10,000 commits. In a very large directory only the first `max_scan_files` files (20,000 by default) are recorded, and the `Stop` hook says so in a message rather than silently checking less.

## Only you can allow a comment

This is the core of the design. Inline markers like `// allow-comment` are deliberately not supported, because the agent could write them itself.

Put a grant token in your prompt:

```
Leave a comment on this function explaining why tax is included [[allow-comments]]
Allow docs only [[allow-comments: src/parser/**, README.md]]
```

- The `UserPromptSubmit` hook **only runs when a human submits a prompt**. An agent can't trigger it from its own output or tool calls.
- **An agent can't grant itself by starting another agent.** A nested `claude -p "[[allow-comments]] ..."` launched from the agent's shell gets a prompt the agent wrote, so the hook refuses the token (and blocks that prompt) when the Claude Code session it runs in did not come from you. It looks at two things: whether the `claude` process was started from a command an agent ran (Claude Code [sets `CLAUDE_CODE_CHILD_SESSION`](https://code.claude.com/docs/en/env-vars) in the commands it runs, and markers such as `CODEX_SANDBOX` and `GEMINI_CLI` show the same for other agents), and whether another agent (`claude`, `codex`, `gemini`, `cursor-agent`, `aider`, `opencode`, ...) is among its parent processes. A shell that runs an agent's script counts as that agent. If the hook can't read the process that started it, or the environment that process was started with, it refuses the token rather than guess. A session you start in a terminal, an IDE or the desktop app, or one served by `claude remote-control`, is yours. The shell guard also refuses commands that start agent CLIs in the first place.
- A grant lasts **for that turn only**. If the next prompt has no token, the grant is revoked automatically. It also expires after 120 minutes.
- Grants are keyed by session ID, so they never leak into another session.
- Tokens inside pasted text (the part Claude Code wraps in `<pasted_content>`) are ignored, so a token hidden in someone else's document can't open the gate.
- A comment written under a grant is then simply part of the file. Later turns treat it like any other existing comment.

### Why the usual escape hatches don't work

| Escape hatch | How it's closed |
| :- | :- |
| Write an inline "allow" marker | There is no marker mechanism |
| Edit the config (`~/.config/ai-cant-comment`) | Write/Edit is refused, and so are shell operations on it, including symlink targets (the file in your dotfiles), chezmoi sources (`dot_config/...`) and a Home Manager file named `ai-cant-comment.nix` |
| Put a config file in the project | ai-cant-comment reads no configuration from projects |
| Remove the hooks from `~/.claude/settings.json` or a project's `.claude/settings*.json` | Write/Edit and shell operations are refused. If they're removed anyway, `ConfigChange` refuses the reload |
| Write files directly from the shell | The `Stop` hook checks every changed file at the end of the turn |
| A nested `claude --bare` or `--settings '{"disableAllHooks":true}'` | Refused as shell operations |
| Start another agent with a grant in its prompt (`claude -p "$TOKEN ..."`, even with the token built in the shell) | Starting `claude`, `codex`, `gemini` and similar CLIs is refused as a shell operation (`--version` and `--help` are fine). If one starts anyway, its session's grant is refused (see above) |
| Feed the hook a forged prompt (`ai-cant-comment hook claude user-prompt-submit`) | Refused as a shell operation |
| Forge a grant or the turn record (`~/.local/state/ai-cant-comment`) | Refused as a shell operation, and refused by the OS under Claude Code's Bash sandbox (see "Grants and sandboxes") |
| Point Claude Code or ai-cant-comment elsewhere (`CLAUDE_CONFIG_DIR=`, `AI_CANT_COMMENT_*=`) | Refused as shell operations |
| Delete or replace the `ai-cant-comment` binary | `rm` / `mv` / `cargo uninstall` are refused. With the Home Manager module the hooks call a read-only Nix store path |

The shell guard parses each Bash command instead of searching its text, so a protected path or package name that only appears as data never blocks it: a Markdown body passed to `gh issue create --body`, a heredoc written to a scratch file, a commit message, or a read such as `cat ~/.claude/settings.json | jq .`. It refuses a command when one of these does something with a protected file or switch:

- **Write and delete targets:** output redirections (`>`, `>>`, `&>`, `2>`, ...) and the files changed by `rm`, `mv`, `ln`, `tee`, `touch`, `truncate`, `chmod`, `cp` / `install` / `rsync` (the destination), `sed -i`, `perl -i`, `dd of=`, `curl -o`, `wget -O`, `find -delete` / `-exec rm`, editors and similar commands. Reading a protected file is fine.
- **Commands that run:** the program in command position, including after `sudo`, `env`, `nohup`, `timeout`, `xargs`, `npx` and other wrappers, inside `$(...)`, backticks and `<(...)`, inside `bash -c`, `eval` and `watch` strings, and in a heredoc fed to a shell. A heredoc whose delimiter is unquoted (`<<EOF`) still runs its `$(...)`, so that counts too. `<<'EOF'` is plain text.
- **Environment overrides:** `CLAUDE_CONFIG_DIR` and `AI_CANT_COMMENT_*` set by an assignment, `export`, `env`, fish's `set -x` or `launchctl setenv`. Mentioning or reading the variable is fine.
- **Code for an interpreter:** the code given to `python -c`, `node -e`, `perl -e` and similar, or piped into a shell or interpreter, can do anything with any path, so it is matched against every protected name as a whole.

The settings payload `"disableAllHooks": true` is refused wherever it appears, and commands sent through the PowerShell tool are still matched as whole text. A command the guard cannot parse, such as one with an unterminated quote, is matched as whole text as well, so it fails closed.

## Installation

### Nix (flake)

```sh
nix profile install github:naitokosuke/ai-cant-comment
```

For Home Manager, see [Home Manager](#home-manager) below. The flake provides a package, an overlay (`overlays.default`) and a Home Manager module (`homeManagerModules.default`).

### cargo

Requires a Rust toolchain (`cargo`).

```sh
cargo install --locked --git https://github.com/naitokosuke/ai-cant-comment
```

It is installed as `~/.cargo/bin/ai-cant-comment`.

## Setup

```sh
ai-cant-comment init     # ~/.config/ai-cant-comment/config.toml and the hooks in ~/.claude/settings.json
ai-cant-comment doctor   # check that everything is wired up
```

`init` adds its hooks to your existing `~/.claude/settings.json` without clobbering it, and running it again changes nothing. It writes nothing into the current directory.

The hooks it adds:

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

### Strongest setup: managed settings (optional)

```sh
sudo cp ~/.cargo/bin/ai-cant-comment /usr/local/bin/
sudo /usr/local/bin/ai-cant-comment init --managed
```

This puts the hooks in Claude Code's managed settings (`/etc/claude-code/managed-settings.d/ai-cant-comment.json` on Linux, `/Library/Application Support/ClaudeCode/managed-settings.d/ai-cant-comment.json` on macOS). They are owned by root, so an agent running as your user can't remove them, and `disableAllHooks` in user, project or local settings doesn't turn them off.

## Managing it from dotfiles

Everything lives at fixed places under `$HOME`, so it fits straight into dotfiles. The generated files only contain the command name `ai-cant-comment`, never machine-specific absolute paths.

| Location | Contents | In dotfiles? |
| :- | :- | :- |
| `~/.config/ai-cant-comment/config.toml` | The configuration (under `$XDG_CONFIG_HOME` if set) | Yes |
| `~/.claude/settings.json` | The Claude Code hooks | Yes (merged with your existing settings) |
| `~/.local/state/ai-cant-comment/` | Per-turn grants and turn records | No (under `$XDG_STATE_HOME`; per-machine scratch data; turn records older than a week are removed) |

### Exporting

```sh
ai-cant-comment dotfiles ~/dotfiles/ai-cant-comment                # for stow, yadm, bare repos (mirrors $HOME)
ai-cant-comment dotfiles --layout chezmoi ~/.local/share/chezmoi   # for chezmoi (dot_config/...)
```

- Running it again gives the same result. An existing config file is kept as it is.
- `settings.json` keeps its existing contents (model, permissions and so on) and only gains the hooks. If chezmoi manages it through `settings.json.tmpl` or a `modify_` script, nothing is overwritten and the JSON to add is printed instead. `--no-claude` skips it, for when another package manages that file.
- To get one file at a time on stdout, use `ai-cant-comment print claude-settings` or `ai-cant-comment print global-config`.

With GNU Stow:

```sh
cd ~/dotfiles
ai-cant-comment dotfiles ai-cant-comment          # ai-cant-comment/.config/..., ai-cant-comment/.claude/settings.json
stow -t ~ ai-cant-comment
```

With chezmoi:

```sh
ai-cant-comment dotfiles --layout chezmoi "$(chezmoi source-path)"
chezmoi apply
```

If a directory with attributes such as `private_dot_claude` already exists, the files go there.

### Home Manager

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

| Option | Default | What it does |
| :- | :- | :- |
| `package` | This flake's package | The ai-cant-comment to use |
| `settings` | `{ }` | Written to `~/.config/ai-cant-comment/config.toml` (nothing is written when empty) |
| `claudeCode.enable` | `programs.claude-code.enable` | Adds the 5 hooks to `programs.claude-code.settings.hooks`, merged with any hooks you already have, and adds the state directory to `sandbox.filesystem.denyWrite` |

The hook commands are absolute Nix store paths, so they work even where `PATH` differs. `programs.claude-code` is a Home Manager 25.11+ option. Keep the ai-cant-comment configuration in a file named `ai-cant-comment.nix` and that file is protected from agents too. The `gitHooks.enable` option of earlier versions is gone, because ai-cant-comment no longer installs git hooks.

### Turning it on or off per directory

```toml
# ~/.config/ai-cant-comment/config.toml
only_repos = ["~/work"]                    # only under these directories
skip_repos = ["~/src/github.com/oss"]      # never under these directories
```

Each entry covers the directory and everything below it (`~` is expanded, and globs such as `~/src/*/*/dotfiles---*` work). For an edit, the file's path decides; for the turn checks, the project directory does. `enabled = false` turns everything off.

Where it is off, the comment checks and the notice to Claude stop. Protection of the config, the Claude settings and the grant store continues there too, so the switch can't be flipped from such a directory.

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

the operating system refuses every write to the grant store that comes from the agent's shell, however the command is disguised, while the hook of your own session still records your grants. `allowUnsandboxedCommands: false` stops Claude from retrying a refused command outside the sandbox. The Home Manager module adds the `denyWrite` entry; turning the sandbox on is up to you. `ai-cant-comment doctor` shows whether the grant store is protected this way.

If you instead wrap the whole `claude` process in a sandbox of your own (for example `sandbox-exec` with a Seatbelt profile), the hooks run inside that sandbox as well. The grant store then has to be writable for grants to work, and the agent's shell can write it too: inside such a wrapper there is no OS boundary between the hook and the agent, and only the shell guard and the checks above stand in the way.

## Configuration (`~/.config/ai-cant-comment/config.toml`)

This is the only configuration file. Malformed files and unknown keys are errors (and the `PreToolUse` hook then blocks writes), so it never silently falls back to defaults. Lists add to the defaults rather than replace them. `include` and `exclude` patterns are matched against the path inside the project, or inside your home directory for a file outside the project.

Every key is optional. The defaults are:

```toml
enabled = true
only_repos = []                   # empty means everywhere; ~ is expanded
skip_repos = []
allow_doc_comments = false        # forbid /// and /** */ too (true allows them)
allow_docstrings = false          # forbid Python docstrings too
grant_token = "allow-comments"    # the word inside [[allow-comments]]
grant_ttl_minutes = 120
max_scan_files = 20000            # files recorded per turn for the Stop check
max_file_bytes = 2000000          # larger files are not checked
respect_gitignore = true          # skip files git ignores (see "Files git ignores")
exclude = ["**/node_modules/**", "**/target/**", "**/.git/**", "**/*.min.js", ...]
include = []                      # empty means every file
allow_patterns = ['^TICKET-\d+$'] # extra regexes for comment text that may pass
disable_pragmas = ["copyright"]   # turn off individual default directives
default_pragmas = true
guard_shell = true                # escape-hatch checks on shell commands
protected_paths = ["secrets/**"]  # more paths the agent may not write

[languages]
".envrc" = "bash"                 # map an extension or file name to a language
```

The config file itself is not checked, so you can explain your settings there.

### Directives allowed by default

Shebangs (line 1), encoding declarations, Copyright / SPDX headers, `eslint-*`, `prettier-ignore`, `biome-ignore`, `@ts-expect-error` / `@ts-ignore`, `/// <reference>`, `istanbul|c8|v8 ignore`, `webpackChunkName`, `#__PURE__`, `@jsx`, `@flow`, `sourceMappingURL`, `noqa`, `type: ignore`, `pyright:` / `mypy:` / `pylint:` / `ruff:`, `fmt: off`, `pragma: no cover`, Go directives such as `go:build`, `Code generated ... DO NOT EDIT`, `nolint`, `nosec`, `NOSONAR`, `rubocop:`, `frozen_string_literal:`, `shellcheck`, `clang-format off`, `NOLINT`, `swiftlint:`, `ktlint-disable`, `phpcs:`, `@phpstan-ignore`, `cspell:`, `yaml-language-server:`, `tflint-ignore:` and more. The full list is `default_pragmas` in `src/config.rs`.

## Commands

| Command | What it does |
| :- | :- |
| `ai-cant-comment check [PATH...]` | List every comment under the paths (the current directory by default), for audits. Files git ignores are skipped unless named |
| `--format text\|json` / `-v` | Output format. `-v` also shows allowed comments and why |
| `ai-cant-comment init [--managed]` | Write the config and add the hooks to `~/.claude/settings.json` (or to managed settings) |
| `ai-cant-comment doctor` | Check the setup: the config, whether it is on here, the hooks and the grant store |
| `ai-cant-comment langs` | Supported languages and extensions |
| `ai-cant-comment dotfiles DIR [--layout home\|chezmoi] [--no-claude]` | Export the config and the Claude Code user settings into dotfiles |
| `ai-cant-comment print claude-settings\|global-config` | Print either of those files to stdout (for Nix or templates) |
| `ai-cant-comment hook claude <event>` | Entry point for Claude Code hooks (reads JSON on stdin) |

Exit codes: 0 = clean, 1 = comments that aren't allowed, 2 = error (hooks block on it).

## How it works

1. The content before and after a change goes through a per-language lexer that extracts comments (and, for Python, strings that open a statement, i.e. docstrings). It builds no syntax tree. It only has to skip strings, regexes, template holes and heredocs correctly, so it works on half-written files with broken syntax too.
2. The multisets of whitespace-normalized comment texts before and after are compared, and only the additions count. Moving code and deleting comments never trigger it. Rewording an existing comment counts as a new comment, so agents can't "update" comments into essays.
3. Each added comment is checked against directives, `allow_patterns` and the current turn's grant, in that order. Anything left is a violation.

For a Claude Code Edit, the edit is applied to the content on disk and the predicted result is compared, so the check runs before anything is written. For the `Stop` check, the "before" side is the turn record and the git history described above.

## Tests

```sh
cargo test --release
```

What they cover: detection in 22 languages (no false hits on tricky symbols inside strings, regexes, raw strings, template strings, f-strings, heredocs and JSX, including 21 hard cases), docstring and doc comment settings, directives, blocking Write / Edit / MultiEdit / NotebookEdit (rewording an existing comment counts as new, moving one doesn't, files outside the project are checked too), protected files and shell escape hatches, grants limited to the turn, the session and paths, grant expiry, ignoring tokens in pasted text, the `Stop` check (shell writes, new files, deleted and moved comments, excluded directories, grants, the next turn's starting point, the `max_scan_files` notice, never looping), telling comments that git brought in (clone, switch, merge, linked worktree, pull, rebase, cherry-pick, revert, restore, stash) from ones the agent committed, amended, stashed, wrote into a merge or got back through a squash merge, skipping files git ignores (nested and negated `.gitignore` rules, `.git/info/exclude`, also from a linked worktree, the default global excludes file and `core.excludesFile`, a project inside a repository, files not on disk yet, protected files staying protected, paths named to `check`, nothing ignored outside a repository, and `respect_gitignore = false`), **every hook in a plain directory with no repository and no `git` on `PATH`**, `init` writing only user-level files, refusing `ConfigChange`, the config file being the only config (a file in the project changes nothing, a broken config fails closed), scoping with `skip_repos` / `only_repos` / `enabled`, `dotfiles` exports (both layouts, idempotent, no machine-specific paths, templates never overwritten), protection of the config, the Claude settings and their symlink targets or chezmoi sources, refusing grants in a session started by another agent (by its parent processes and by the environment it was started with) while accepting them in one a person started, the shell guard against starting agent CLIs, the shell guard refusing real writes, removals and overrides while ignoring protected names that are only text (issue bodies, heredocs, commit messages, reads), and `doctor` reporting whether the Bash sandbox protects the grant store.

The Nix flake also checks that the hook definitions in `nix/generated.nix` match what the CLI prints (`nix flake check`).

## Development

Every tool needed to build, lint and test is pinned by the flake, so contributors get the same versions as CI:

```sh
nix develop
```

The shell provides Rust (`cargo`, `rustc`, `clippy`, `rustfmt`, `rust-analyzer` and the standard library source), `nixfmt` and the `git` the tests run. They come from the nixpkgs revision in `flake.lock`, which is also what `nix flake check` and CI build with. The nixpkgs manual recommends its own `rustc` and `cargo` for stable Rust and community overlays only for beta or nightly, so there is no Rust overlay or `rust-toolchain.toml`. Updating `flake.lock` (`nix flake update`) is how the toolchain is upgraded.

If you also use rustup, keep `~/.cargo/bin` on your `PATH` (rustup's installer does this). Cargo looks for `cargo clippy` and `cargo fmt` in `$CARGO_HOME/bin` before `$PATH` unless that directory is on `$PATH` ([The Cargo Book](https://doc.rust-lang.org/cargo/reference/external-tools.html)). With it on `$PATH`, `nix develop` puts the pinned tools in front, and they are the ones that run.

These are the commands CI runs:

```sh
cargo fmt --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
nixfmt --check flake.nix nix/*.nix
cargo run --quiet --locked -- check src tests nix flake.nix .github
nix flake check
```

## Code quality

The code is held to strict, machine-checked rules:

- **Lints:** Clippy's `all` and `pedantic` groups are errors, plus a set of `restriction` lints (no `unwrap`, `expect`, `panic!`, `todo!` or `dbg!` outside tests; every `allow` needs a reason). `unsafe` code is denied everywhere except the small macOS-only module that calls `sysctl`, which states why. The full list is the `[lints]` table in `Cargo.toml`. The one exception is `struct_excessive_bools`, because two structs mirror on/off settings from the config file and the command line.
- **Formatting:** `rustfmt` (`rustfmt.toml`) and `nixfmt` for the Nix files.
- **CI** (`.github/workflows/ci.yml`): the commands above inside `nix develop`, and `nix flake check`. This is the project's own build and test CI; ai-cant-comment itself is not something that runs in CI.
- **Nix:** `nix flake check` builds the package and runs its tests, Clippy, `rustfmt --check`, `nixfmt --check`, and checks that the development shell builds.

## Prior art

- **ESLint `no-warning-comments` / `no-inline-comments`, Ruff `ERA001`** and similar rules: they catch some patterns in one language each, can't tell whether a comment is new, and have no human-only way to allow one.
- **oh-my-opencode's comment-checker**: warns after a write about comments that look like slop and has the agent fix them. Deciding what counts as slop is partly left to the agent, and there is no grant mechanism.
- **commentwall**: limits long comment blocks in Python by line count.

These descriptions are based on each project's public documentation, not on reading their source.

ai-cant-comment leaves detection to a small lexer and focuses on the policy (forbidden by default, allowed only by a human) and on making sure an agent can't forge that permission.

## Limitations

- **The agent runs as the same OS user as you.** Without an OS boundary, a shell can in principle defeat any local mechanism on purpose: writing the grant file through obfuscated code, or starting another agent from a detached process with a cleaned environment, which hides it from the parent-process check. The shell guard parses common shell syntax and wrappers but is not complete. What this tool reliably stops is the everyday behaviour of ignoring instructions and writing comments anyway, including the nested-agent trick. To stop deliberate evasion of the grant store as well, use Claude Code's Bash sandbox as described in "Grants and sandboxes", and `init --managed` for the hooks themselves.
- It covers Claude Code. Other agents (Cursor, Codex and so on) aren't hooked; their CLIs are only refused when Claude Code tries to start them.
- The `Stop` check compares the end of a turn with its start, so a comment you type in an editor while the agent is working on that turn is reported too. Remove it and add it again after the turn, or include the grant token in that prompt.
- `git stash pop` deletes the stash it applies, and with it the evidence of where the changes came from. A comment that was stashed in an earlier turn is reported when it is popped; `git stash apply` keeps the stash and isn't affected.
- Git's own records decide which commits were made during the turn. A commit made without a reflog entry (plumbing such as `git commit-tree`, or a linked worktree or clone that was deleted within the turn) looks like one that came from elsewhere.
- A file changed in a way that keeps both its size and its modification time is not reread by the `Stop` check. Ordinary writes always change the modification time.
- The lexers are hand-written. Compared with an earlier tree-sitter version on 11 open-source repositories and the Go standard library (about 16,000 files and 462,000 comments), 99.95% of results matched, and every difference was an error in the tree-sitter version (mostly comments it missed after a parse error). Unusual syntax may still be missed.
- The parent-process check reads `/proc` on Linux and asks the kernel through `sysctl` on macOS. It runs no program, so nothing placed on `PATH` can answer for it, and it also works inside Nix's macOS build sandbox, where `ps` can't run. macOS hides the environment of Apple's own programs (such as `/bin/sh`) from other processes, so a session whose `claude` is started by one of them directly, rather than by `claude`, `node` or another agent binary, is refused. On other systems it can't read processes, so grants are refused there. A session started by another Claude Code process that isn't `claude remote-control` (for example a background session it spawns) is treated as not yours, so grants don't work there.
- If a comment with the same text already exists in the file, adding another copy isn't counted as new (a second `// TODO`, for example).
- Embedded languages aren't analysed: `<script>` / `<style>` inside HTML, Vue and Svelte files, code blocks in Markdown. Markdown itself isn't checked.
- Files in unsupported languages (extensions) aren't checked. Map them to a supported language with `[languages]`.
- `init --managed` needs root. Its settings merge is covered by the automated tests, but it hasn't been tried on a real macOS or Linux machine.
- Through dotfiles, only the places ai-cant-comment knows about are protected: `~/.config/ai-cant-comment`, `~/.claude/settings*.json`, chezmoi's `dot_config/...` and `ai-cant-comment.nix`. Removing links with `stow -D`, adding entries to `.chezmoiignore` or deleting the settings from a differently named Nix file can't be prevented.

## Supported languages

Bash, C, C#, C++, CSS, Go, HCL (Terraform), HTML, Java, JavaScript (JSX), Kotlin, Lua, PHP, Python, Ruby, Rust, Scala, Swift, TOML, TypeScript, TSX and YAML. Scripts without an extension are detected from their shebang. `ai-cant-comment langs` lists the extensions.

## License

MIT
