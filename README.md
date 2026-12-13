# ai-cant-comment

AI コーディングエージェントが勝手に書くコメントを、**機械的に**止める CLI です。
コメントは、人間が明示的に許可したときだけ入ります。

「コメントを書くな」と指示しても AI は平然と無視します。なので ai-cant-comment は、お願いではなく仕組みで止めます。

```
$ AI が Edit で "# Calculate the total price of all items" を足そうとする

BLOCKED by ai-cant-comment: this Edit on cart.py adds 1 new comment(s). ...
  cart.py:2:5  # Calculate the total price of all items
What to do: redo the change WITHOUT these comments. ...
```

- Rust 製の単一バイナリで、サイズは約 1.9MB、実行時の依存はありません（git だけ使います）。言語ごとの字句解析を自前で書いているので、`"http://..."` のような文字列、正規表現、ヒアドキュメントの中の `//` や `#` を誤検出しません。
- 判定するのは**今回の変更で増えたコメントだけ**。既存のコメント、移動したコード、ファイル名の変更は対象外です。
- `# noqa`、`// eslint-disable-next-line`、`//go:build`、shebang などのツール用ディレクティブは、最初から通ります。
- 22 言語に対応しています（一覧は末尾）。

## 4 層で止める

| 層 | いつ | 何を止めるか | 対象エージェント |
| :- | :- | :- | :- |
| 1. Claude Code `PreToolUse` | ファイルに書く**前** | Write / Edit / MultiEdit / NotebookEdit / MCP 書き込みで増えるコメント。エージェントが設定・台帳・フックに触る操作 | Claude Code |
| 2. Claude Code `Stop` | ターン終了時 | `cat > file` などシェル経由で書かれたコメント。見つかればターンを終わらせず、AI に消させる | Claude Code |
| 3. git pre-commit | コミット時 | ステージされた変更で増えたコメント | すべて（Cursor、Codex、Copilot、人間） |
| 4. CI（GitHub Action） | PR | ベースブランチからの差分で増えたコメント | すべて。ローカルで `--no-verify` されても止まる最後の砦 |

ほかに、Claude Code の `ConfigChange` フックで「フックを外す」「`disableAllHooks` にする」設定変更の再読み込みを拒否し、`SessionStart` フックでセッション開始時にルールを AI に伝えます（無駄な書き直しが減ります）。

## 許可は人間にしか出せない

ここが設計の核心です。`// allow-comment` のような行内マーカーは、AI が自分で書けてしまうので採用していません。

### 1. プロンプトに許可語を書く（Claude Code）

```
この関数に、税込み計算にした理由をコメントで残して [[allow-comments]]
docs だけ許可 [[allow-comments: src/parser/**, README.md]]
```

- `UserPromptSubmit` フックは、**人間がプロンプトを送信したときにしか動きません**。AI が自分の出力やツール呼び出しで発火させることはできません。
- 許可は**そのターン限り**です。次のプロンプトに許可語がなければ、自動で取り消されます。期限も 120 分です。
- 許可はセッション ID ごとなので、別セッションには効きません。
- 貼り付けたテキスト（Claude Code が `<pasted_content>` で囲む部分）の中の許可語は無視します。他人が書いた文書に紛れた許可語で通ってしまうのを防ぐためです。
- 許可中に入ったコメントは、フック自身が承認台帳 `.ai-cant-comment-approved` に記録します。これで pre-commit と CI も通ります。

### 2. 端末で `ai-cant-comment approve`（エディタで自分で書いたコメントなど）

```
$ ai-cant-comment approve --staged
a.py:3:9: line comment not allowed: # why: upstream API is 1-based
To approve these comments, type K7QM and press Enter:
```

- 毎回ランダムな 4 文字のコードを `/dev/tty` から入力させます。`/dev/tty` がない環境（エージェントのシェルなど）や、`CLAUDECODE` などエージェントの環境変数がある場合は拒否します。
- `install` した pre-commit は `--interactive` 付きなので、人間が端末からコミットした場合はその場で承認できます（承認すると台帳も自動でステージされます）。

### 3. CI では台帳の差分を人間がレビューする

- CI は台帳で承認済みのコメントを `::notice` として PR に表示するので、レビュアーは「何が承認されたか」を行単位で見られます。
- `.github/CODEOWNERS` に `/.ai-cant-comment-approved` と `/.ai-cant-comment.toml` を書き、ブランチ保護で code owner のレビューを必須にすると、**サーバー側で**エージェントが承認を偽造できなくなります。

```
/.ai-cant-comment-approved @your-name
/.ai-cant-comment.toml     @your-name
```

### エージェントが抜け道を使えない理由

| 抜け道 | 塞ぎ方 |
| :- | :- |
| 行内に「許可」マーカーを書く | マーカー方式を採用していない |
| `.ai-cant-comment.toml` や台帳を書き換える | Write/Edit を拒否。シェルで触る操作も拒否。CI では CODEOWNERS |
| `.claude/settings.json` からフックを外す | Write/Edit とシェル操作を拒否。外れても `ConfigChange` で再読み込みを拒否 |
| `git commit --no-verify` / `-n`、`core.hooksPath`、`SKIP=`、`HUSKY=0` | シェル操作を拒否。それでも CI で止まる |
| シェルでファイルに直接書く | `Stop` フックがターン終了時に差分を検査 |
| 入れ子の `claude --bare` や `--settings '{"disableAllHooks":true}'` | シェル操作を拒否 |
| `ai-cant-comment approve` を実行する | シェル操作を拒否。さらに TTY とランダムコードが必要 |
| 許可ファイル（`~/.local/state/ai-cant-comment`）を偽造する | シェル操作を拒否。ただし下の「限界」を参照 |
| グローバル設定（`~/.config/ai-cant-comment`）やグローバル git フックを書き換える | Write/Edit とシェル操作を拒否。シンボリックリンクの実体（dotfiles 側のファイル）や chezmoi のソース（`dot_config/...`）も同じく拒否 |
| `~/.gitconfig` の `core.hooksPath` を消す、`[include]` で別の設定を読ませる | その行が変わる Edit だけを拒否（名前やエイリアスの変更は通す）。`git config --global` での変更も拒否 |
| `HOME=` / `XDG_CONFIG_HOME=` / `GIT_CONFIG_GLOBAL=` を変えて別の設定で commit する | シェル操作を拒否 |
| `ai-cant-comment` 本体を消す・差し替える | `rm` / `mv` / `cargo uninstall` を拒否。git フックは本体が見つからないと commit を止める |

## インストール

### Nix（flake）

```sh
nix profile install github:naitokosuke/ai-cant-comment
```

home-manager で使う場合は、下の「[home-manager](#home-manager)」を見てください。パッケージ、overlay（`overlays.default`）、home-manager モジュール（`homeManagerModules.default`）を出しています。

### cargo

Rust ツールチェーン（`cargo`）が必要です。

```sh
cargo install --locked --git https://github.com/naitokosuke/ai-cant-comment
```

`~/.cargo/bin/ai-cant-comment` に入ります。dotfiles のブートストラップスクリプトに入れるなら、次の 1 行で「未インストールのときだけ入れる」ようにできます。

```sh
command -v ai-cant-comment >/dev/null 2>&1 || cargo install --locked --git https://github.com/naitokosuke/ai-cant-comment
```

### 軽さ

| | サイズ | `--version` | Claude Code の PreToolUse 1 回 | `check --staged` |
| :- | -: | -: | -: | -: |
| ai-cant-comment | 約 1.9MB | 約 1.6ms | 約 8ms | 約 14ms |

PreToolUse の時間は、ほとんどがプロセスの起動と `git config` の呼び出し 1 回です（Linux x86_64 での計測）。tree-sitter を使っていた初期版（35MB）と比べ、サイズは 95% 小さく、大きなリポジトリ全体の `check --all` は約 7 倍速くなりました。

## セットアップ

対象リポジトリのルートで実行します。

```sh
ai-cant-comment init          # .ai-cant-comment.toml、.claude/settings.json のフック、.git/hooks/pre-commit
ai-cant-comment init --github # .github/workflows/ai-cant-comment.yml も作る
ai-cant-comment doctor        # 各層がつながっているか確認
```

`init` は既存の `.claude/settings.json` を壊さずにフックを追記し、何度実行しても同じ結果になります。

### Claude Code（`.claude/settings.json`）

`init --claude` は次の内容を追記します。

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

全プロジェクトに効かせるなら `ai-cant-comment init --claude --user`（`~/.claude/settings.json`）。

### いちばん強い構成: managed settings（任意）

```sh
sudo cp ~/.cargo/bin/ai-cant-comment /usr/local/bin/
sudo /usr/local/bin/ai-cant-comment init --managed
```

Claude Code の managed settings（Linux は `/etc/claude-code/managed-settings.d/ai-cant-comment.json`、macOS は `/Library/Application Support/ClaudeCode/managed-settings.d/ai-cant-comment.json`）にフックを入れます。root 所有なので、あなたと同じ権限で動くエージェントには消せません。user・project・local 側の `disableAllHooks` でも無効化されません。

### git pre-commit

`init` が `.git/hooks/pre-commit` を作ります。すでにあれば、追記する 1 行を表示します。

```sh
ai-cant-comment check --staged --interactive || exit 1
```

[pre-commit](https://pre-commit.com) を使う場合（このリポジトリを GitHub などに置いたうえで）:

```yaml
repos:
  - repo: https://github.com/naitokosuke/ai-cant-comment
    rev: v0.1.0
    hooks:
      - id: ai-cant-comment
```

lefthook や husky なら `ai-cant-comment check --staged` を呼ぶだけです。

### CI（GitHub Actions）

このリポジトリを GitHub に置くと、そのまま Action として使えます。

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

`@main` ではなくタグ（例 `@v0.1.0`）に固定すると、ビルド済みバイナリのキャッシュが効きます。ほかの CI では `ai-cant-comment check --base origin/main --format github`（または `--format json`）を実行します。違反があると終了コード 1 です。

## dotfiles で管理する

全リポジトリ共通の設定は、すべて `$HOME` の下の決まった場所に置けるので、dotfiles でそのまま管理できます。書き出すファイルには `ai-cant-comment` というコマンド名しか入らず、マシン固有の絶対パスは入りません。

| 置き場所 | 中身 | dotfiles に入れる |
| :- | :- | :- |
| `~/.config/ai-cant-comment/config.toml` | 全リポジトリ共通の設定（`$XDG_CONFIG_HOME` があればその下） | 入れる |
| `~/.config/git/hooks/*` | 全リポジトリで動く git フック（`core.hooksPath` で指定） | 入れる |
| `~/.claude/settings.json` | Claude Code のフック（全プロジェクトに効く） | 入れる（既存の設定とマージ） |
| `~/.gitconfig` の `[core] hooksPath` | 上のフックを有効にする 1 行 | 入れる |
| `~/.local/state/ai-cant-comment/` | そのターンの許可と Stop フックの基準 | 入れない（`$XDG_STATE_HOME` の下。マシンごとの一時データ） |
| 各リポジトリの `.ai-cant-comment.toml` / `.ai-cant-comment-approved` | リポジトリ固有の設定と承認台帳 | 入れない（各リポジトリにコミット。CI が読むのはこちら） |

### 書き出す

```sh
ai-cant-comment dotfiles ~/dotfiles/ai-cant-comment                    # stow、yadm、bare リポジトリ、home-manager 向け（$HOME と同じ名前）
ai-cant-comment dotfiles --layout chezmoi ~/.local/share/chezmoi # chezmoi 向け（dot_config/...、executable_...）
```

- 何度実行しても同じ結果になります。既にあるファイルは、ai-cant-comment が書いたものだけ更新し、手書きのフックや設定はそのまま残します（残したものは一覧に出ます）。
- `settings.json` は既存の内容（モデルや権限など）を残したままフックを追記します。chezmoi で `settings.json.tmpl` や `modify_` スクリプトを使っている場合は上書きせず、追記する JSON を表示します。
- git フックは標準のフック名ぶん（`pre-commit`、`commit-msg`、`pre-push` など 23 個）を書き出します。`core.hooksPath` を設定すると各リポジトリの `.git/hooks` は読まれなくなるため、各フックは「`pre-commit` なら ai-cant-comment で検査 → そのリポジトリ自身の同名フックがあれば実行」という中継をします。既存の pre-commit や commit-msg フックも今までどおり動きます。
- フックが `ai-cant-comment` を見つけられないとき、既定では commit を止めます（AI が本体を消して抜けるのを防ぐため）。新しいマシンで先に dotfiles を展開する手順なら `--if-missing warn` で警告だけにできます。
- 個別に欲しいときは `ai-cant-comment print claude-settings`、`ai-cant-comment print git-hook`、`ai-cant-comment print global-config` で標準出力に出せます。

書き出したあと、gitconfig に 1 行加えます（dotfiles の gitconfig に書けば全マシンに入ります）。`~` は git が展開するので、マシンごとのパスは不要です。

```ini
[core]
	hooksPath = ~/.config/git/hooks
```

### GNU Stow

```sh
cd ~/dotfiles
ai-cant-comment dotfiles ai-cant-comment          # ai-cant-comment/.config/...、ai-cant-comment/.claude/settings.json
stow -t ~ ai-cant-comment
```

`~/.claude/settings.json` を別のパッケージで管理しているなら、そのパッケージのディレクトリを指定してください（`ai-cant-comment dotfiles claude --no-git-hooks` など）。

### chezmoi

```sh
ai-cant-comment dotfiles --layout chezmoi "$(chezmoi source-path)"
chezmoi apply
```

`private_dot_claude` のように属性付きのディレクトリが既にあれば、そちらに書きます。

### home-manager

flake の入力に加えて、モジュールを読み込みます。

```nix
# flake.nix
inputs.ai-cant-comment.url = "github:naitokosuke/ai-cant-comment";
inputs.ai-cant-comment.inputs.nixpkgs.follows = "nixpkgs";

# home-manager の sharedModules（または modules）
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

`enable = true` で次のものが入ります。

| オプション | 既定値 | 内容 |
| :- | :- | :- |
| `package` | この flake のパッケージ | 使う ai-cant-comment |
| `settings` | `{ }` | `~/.config/ai-cant-comment/config.toml` に書く内容（空なら書かない） |
| `gitHooks.enable` | `true` | `programs.git.hooks` に 23 個のフックを入れる（`core.hooksPath` が設定されます）。各フックは、リポジトリ自身の同名フックにも中継します |
| `claudeCode.enable` | `programs.claude-code.enable` | `programs.claude-code.settings.hooks` に 5 つのフックを足す。既存のフックとはマージされます |

フックのコマンドは Nix ストアの絶対パスになるので、GUI の git クライアントのように `PATH` が違う環境でも動きます。`programs.git.hooks` と `programs.claude-code` は Home Manager 25.11 以降のオプションです。ai-cant-comment 関連は `ai-cant-comment.nix` という名前のファイルにまとめると、そのファイルもエージェントから保護されます。

### リポジトリごとに有効・無効を切り替える

グローバルの pre-commit は、AI だけでなくあなたが手で書いたコメントにも反応します（端末からの commit なら、その場で確認コードを入れて承認できます）。仕事のリポジトリだけで効かせたい、OSS では切りたい、といった場合はグローバル設定で範囲を決めます。

```toml
# ~/.config/ai-cant-comment/config.toml
only_repos = ["~/work/**"]          # ここに一致するリポジトリだけで有効
skip_repos = ["~/src/github.com/oss/**"]   # ここに一致するリポジトリでは無効
```

`enabled = false` をグローバルに書いて、使いたいリポジトリの `.ai-cant-comment.toml` に `enabled = true` と書く「オプトイン」型にもできます。リポジトリ側の `enabled` はグローバルの範囲指定より優先します。

無効になったリポジトリでは、コメントの検査、`--no-verify` などの抜け道チェック、Claude への注意書きが止まります。グローバル設定・フック・Claude の設定そのものの保護は、無効なリポジトリの中からでも続きます（そこから全体のスイッチを切られないように）。

### 注意

- リポジトリが自分の `core.hooksPath` を持っていると（husky は `.husky/_` を設定します）、グローバルのフックはそのリポジトリでは使われません。`ai-cant-comment doctor` が警告するので、その場合は `.husky/pre-commit` に `ai-cant-comment check --staged --interactive` を加えてください。CI の検査はこの影響を受けません。
- CI はあなたの `~/.config` を読みません。CI でも同じ判定にしたい設定（docstring を許すなど）は、リポジトリの `.ai-cant-comment.toml` に書いてください。
- dotfiles 化した後に `ai-cant-comment init` を実行すると、ユーザー単位の Claude Code フックやグローバルの git フックが既にあるかを見て、リポジトリ側への重複した追加を省きます（`.ai-cant-comment.toml` は CI のために作ります）。

## 設定（`~/.config/ai-cant-comment/config.toml` と `.ai-cant-comment.toml`）

設定は「既定値 → グローバル（`~/.config/ai-cant-comment/config.toml`）→ リポジトリ（`.ai-cant-comment.toml`）」の順に重なります。

- 真偽値・文字列・数値・`include` は、後ろ（リポジトリ）の値が勝ちます。
- `exclude`、`allow_patterns`、`disable_pragmas`、`protected_paths`、`only_repos`、`skip_repos` は足し合わせます。リポジトリ側の設定で、グローバルや既定の保護を外すことはできません。
- `[languages]` はキーごとにマージし、同じキーはリポジトリ側が勝ちます。
- 書式の誤りや知らないキーはエラーにします（黙って既定値で動かないように）。

すべて省略可能です。既定値は次のとおりです。

```toml
enabled = true                    # false で無効（リポジトリ側の値が最優先）
only_repos = []                   # グローバル用。空なら全リポジトリ。~ が使える
skip_repos = []
allow_doc_comments = false        # /// や /** */ も禁止（true で許可）
allow_docstrings = false          # Python の docstring も禁止
grant_token = "allow-comments"    # [[allow-comments]] の部分
grant_ttl_minutes = 120
exclude = ["**/node_modules/**", "**/vendor/**", "**/dist/**", "**/*.min.js", ...]
include = []                      # 空なら全ファイル
allow_patterns = ['^TICKET-\d+$'] # 追加で通したいコメント本文の正規表現
disable_pragmas = ["copyright"]   # 既定のディレクティブ許可を個別に外す
default_pragmas = true
guard_shell = true                # シェルコマンドの抜け道チェック
protected_paths = [".ai-cant-comment.toml", ".ai-cant-comment-approved", "**/.claude/settings.json", ".git/**", ...]

[languages]
".envrc" = "bash"                 # 拡張子やファイル名を言語に割り当てる
```

`.ai-cant-comment.toml` とグローバルの `config.toml` 自体は検査対象外です（人間が説明を書けるように）。

### 既定で通るディレクティブ

shebang（1 行目）、エンコーディング宣言、Copyright / SPDX ヘッダー、`eslint-*`、`prettier-ignore`、`biome-ignore`、`@ts-expect-error` / `@ts-ignore`、`/// <reference>`、`istanbul|c8|v8 ignore`、`webpackChunkName`、`#__PURE__`、`@jsx`、`@flow`、`sourceMappingURL`、`noqa`、`type: ignore`、`pyright:` / `mypy:` / `pylint:` / `ruff:`、`fmt: off`、`pragma: no cover`、`go:build` などの Go ディレクティブ、`Code generated ... DO NOT EDIT`、`nolint`、`nosec`、`NOSONAR`、`rubocop:`、`frozen_string_literal:`、`shellcheck`、`clang-format off`、`NOLINT`、`swiftlint:`、`ktlint-disable`、`phpcs:`、`@phpstan-ignore`、`cspell:`、`yaml-language-server:`、`tflint-ignore:` など。完全な一覧は `src/config.rs` の `default_pragmas` にあります。

## コマンド

| コマンド | 内容 |
| :- | :- |
| `ai-cant-comment check` | 作業ツリーで HEAD から増えたコメントを報告（既定。未追跡ファイルも含む） |
| `ai-cant-comment check --staged` | ステージ済みの変更（pre-commit 用） |
| `ai-cant-comment check --base origin/main` | merge-base からの差分（CI 用） |
| `ai-cant-comment check --all [PATH...]` | 差分を見ず、全コメントを列挙（棚卸し用） |
| `--format text\|json\|github` / `-v` | 出力形式。`-v` は許可されたコメントと理由も表示 |
| `ai-cant-comment fix [--dry-run]` | 増えたコメントを削除（Cursor などで入ったものの後片付けに）。docstring だけの関数は `pass` に置き換え |
| `ai-cant-comment approve [--staged]` | 人間専用。確認コードを入力して台帳に承認を記録 |
| `ai-cant-comment init [...]` / `doctor` / `langs` | セットアップ、配線確認（グローバル設定・有効か無効か・フックの場所も表示）、対応言語の一覧 |
| `ai-cant-comment dotfiles DIR [--layout home\|chezmoi]` | グローバル設定、グローバル git フック、Claude Code のユーザー設定を dotfiles に書き出す |
| `ai-cant-comment print claude-settings\|git-hook\|global-config` | 上の各ファイルを標準出力に出す（Nix やテンプレート用） |
| `ai-cant-comment hook claude <event>` | Claude Code フックの入口（stdin の JSON を読む） |

終了コード: 0 = 問題なし、1 = 許可されていないコメントあり、2 = エラー（フックではブロック）。

## 判定の仕組み

1. 変更前と変更後の内容を言語ごとの字句解析にかけ、コメント（Python は文の先頭に置かれた文字列 = docstring も）を取り出します。構文木は作らず、文字列・正規表現・テンプレートの穴・ヒアドキュメントを読み飛ばすことだけに集中しているので、書きかけで構文が壊れたファイルでも動きます。
2. 空白を正規化したコメント本文の多重集合で、変更前と変更後を比べます。変更後に増えた分だけが対象です。コードの移動、ファイル名の変更、コメントの削除は引っかかりません。既存コメントの文言を書き換えると、「新しいコメント」として扱います（AI がコメントを「更新」して膨らませるのを防ぐため）。
3. ディレクティブ、設定の許可パターン、台帳の承認（パス + 本文のハッシュ）、そのターンの許可、の順に判定し、どれにも当たらないものを違反とします。

Claude Code の Edit では、ディスク上の内容に編集を適用した結果を予測して比べるので、書き込まれる前に止まります。5,300 行のファイルの Edit で 1 回あたり約 0.06 秒です。

## テスト

```sh
cargo test --release                                            # 27 件
python3 scripts/approve_pty_test.py target/release/ai-cant-comment    # 擬似端末で approve を検証
```

テストの内容: 22 言語の検出精度（文字列・正規表現・raw 文字列・テンプレート文字列・f 文字列・ヒアドキュメント・JSX 内の紛らわしい記号を誤検出しない。21 個の難しいケースを含む）、docstring / doc コメントの設定、ディレクティブ、staged / worktree / base の各モード、移動・リネーム、既存コメントの書き換え、台帳と CI の notice、Write / Edit / MultiEdit / NotebookEdit のブロック、保護ファイルと 12 種類のシェルの抜け道、許可のターン限定・セッション限定・パス限定・期限切れ、貼り付けテキストの許可語の無視、Stop フックでのシェル書き込み検出と無限ループ防止、approve の TTY 必須、fix の削除結果、init のマージと冪等性、実際の `git commit` が pre-commit で止まること、ConfigChange の拒否。

dotfiles 関連の 6 件: グローバル設定とリポジトリ設定の重なり方（保護はリポジトリ側から外せない、壊れた設定はエラー）、`skip_repos` / `only_repos` / `enabled` による切り替え、`dotfiles` の書き出しが冪等でマシン固有のパスを含まないこと（home と chezmoi の両方、テンプレートは上書きしない）、シンボリックリンクで張ったグローバルフックで実際の `git commit` が止まり、リポジトリ自身の pre-commit と commit-msg も動くこと、本体がないときに commit が止まること、グローバル設定・Claude 設定・フックとそのリンク先や chezmoi ソースの保護、gitconfig の `hooksPath` と `[include]` の保護、14 種類のシェルの抜け道、`init` が dotfiles 側の設定を検出して重複を省くこと。

## 先行事例との違い

- **ESLint の `no-warning-comments` / `no-inline-comments`、Ruff の `ERA001`** など: 言語ごとに一部のパターンを拾うだけで、「今回増えたか」の区別も人間だけが出せる許可もありません。
- **oh-my-opencode の comment-checker**: 書き込み後に「slop っぽい」コメントを警告して AI に直させる方式です。何が slop かの判定を AI に委ねる部分があり、許可の仕組みもありません。
- **commentwall**: Python の長いコメントブロックを行数で制限するツールです。

いずれも公開ドキュメントで仕組みを確認したもので、ソースコードまでは読んでいません。

ai-cant-comment は、検出を小さな字句解析器に任せ、「既定で禁止、人間の許可だけで通す」というポリシーと、エージェントが許可を偽造できない経路の設計に集中しています。

## 限界（正直に）

- **エージェントは、あなたと同じ OS ユーザーで動いています。** シェルを使える以上、ローカルの仕組みは原理的には「意図的に」破れます（たとえば難読化したコマンドで許可ファイルを書く）。シェルのガードはパターンによる検査で、完全ではありません。このツールが確実に止めるのは「指示を無視してコメントを書く」いつもの振る舞いです。意図的な回避まで止めたいなら、**CI + CODEOWNERS + ブランチ保護**（サーバー側）と `init --managed` を併用してください。
- 字句解析は自前の実装です。11 個の OSS リポジトリと Go の標準ライブラリ（約 1.6 万ファイル、46 万コメント）で tree-sitter 版と比べ、99.95% が一致しました。残りの差はすべて tree-sitter 版の誤り（構文エラーで取りこぼしたコメントなど）でしたが、珍しい構文で取りこぼす可能性はあります。
- 本物の Claude Code での通し動作は、まだ確認できていません。フックの入出力は公式ドキュメントの仕様（`tool_input.file_path` / `old_string` / `new_string`、終了コード 2 で拒否、`stop_hook_active` など）どおりに実装し、同じ形の JSON を流し込むテストで確認しています。初回は `ai-cant-comment doctor` のあと、実際にコメントを書かせて止まるか試してください。
- 同じ本文のコメントがすでにファイル内にあれば、それと同じ文言の追加は「増えた」と判定されません（例: 2 つ目の `// TODO`）。
- HTML の `<script>` / `<style>` の中、Vue / Svelte / Markdown 内のコードブロックなど、言語の埋め込みは解析しません。Markdown は対象外です。
- 対応していない言語（拡張子）のファイルは検査されません。`[languages]` で既存の文法に割り当てるか、`--all` で棚卸ししてください。
- `approve` とインタラクティブな pre-commit は `/dev/tty` を使うため、Windows のネイティブ環境では使えません（WSL は可）。
- 管理者権限が必要な `init --managed` は、ロジックは自動テスト済みの設定マージを使っていますが、実機の macOS / Linux では試していません。
- dotfiles で守れるのは、ai-cant-comment が知っている場所（`~/.config/ai-cant-comment`、`~/.config/git/hooks` など設定した `core.hooksPath`、`~/.claude/settings*.json`、gitconfig の該当行、chezmoi の `dot_config/...`、`ai-cant-comment.nix`）だけです。`stow -D` でリンクを外す、`.chezmoiignore` に加える、別の名前の Nix ファイルから設定を消す、といった操作は防げません。最後の砦は CI です。
- GUI の git クライアントは `PATH` に `~/.cargo/bin` を含まないことがあり、その場合グローバルフックは「ai-cant-comment が見つからない」として commit を止めます。クライアントの設定で `PATH` を通すか、`--if-missing warn` で書き出してください。
- グローバルフックは `reference-transaction` など頻繁に呼ばれるフックも中継するため、そのたびに sh と `git rev-parse` が 1 回ずつ動きます（数ミリ秒）。
- `Stop` フックは git リポジトリでのみ動きます。基準はプロンプト送信時点の差分なので、そのターンの最中に人間がエディタで書いたコメントも検出されます（その場合は `approve` してください）。

## 対応言語

Bash、C、C#、C++、CSS、Go、HCL（Terraform）、HTML、Java、JavaScript（JSX）、Kotlin、Lua、PHP、Python、Ruby、Rust、Scala、Swift、TOML、TypeScript、TSX、YAML。拡張子のないスクリプトは shebang から判定します。`ai-cant-comment langs` で拡張子の一覧が出ます。

## ライセンス

MIT
