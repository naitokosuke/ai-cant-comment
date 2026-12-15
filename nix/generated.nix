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
