{ lib, exe }:
let
  hook = event: {
    type = "command";
    command = "${exe} hook claude ${event}";
    timeout = 30;
  };
  plain = event: [ { hooks = [ (hook event) ]; } ];
in
{
  hookNames = [
    "applypatch-msg"
    "pre-applypatch"
    "post-applypatch"
    "pre-commit"
    "pre-merge-commit"
    "prepare-commit-msg"
    "commit-msg"
    "post-commit"
    "pre-rebase"
    "post-checkout"
    "post-merge"
    "pre-push"
    "pre-receive"
    "update"
    "proc-receive"
    "post-receive"
    "post-update"
    "reference-transaction"
    "push-to-checkout"
    "pre-auto-gc"
    "post-rewrite"
    "sendemail-validate"
    "post-index-change"
  ];

  hooks = {
    PreToolUse = [
      {
        matcher = "Write|Edit|MultiEdit|NotebookEdit|Bash|PowerShell|Monitor|mcp__.*";
        hooks = [ (hook "pre-tool-use") ];
      }
    ];
    UserPromptSubmit = plain "user-prompt-submit";
    Stop = plain "stop";
    ConfigChange = plain "config-change";
    SessionStart = plain "session-start";
  };
}
