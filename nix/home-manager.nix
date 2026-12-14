self:
{
  config,
  lib,
  options,
  pkgs,
  ...
}:
let
  cfg = config.programs.ai-cant-comment;
  toml = pkgs.formats.toml { };
  exe = lib.getExe cfg.package;
  generated = import ./generated.nix { inherit lib exe; };
  stub = pkgs.runCommand "ai-cant-comment-git-hook" { } ''
    ${exe} print git-hook --command ${exe} > $out
    chmod +x $out
  '';
  hasClaudeCode = options ? programs && options.programs ? claude-code;
in
{
  options.programs.ai-cant-comment = {
    enable = lib.mkEnableOption "ai-cant-comment, which rejects code comments that AI agents add unless you allow them";

    package = lib.mkOption {
      type = lib.types.package;
      default = self.packages.${pkgs.stdenv.hostPlatform.system}.default;
      defaultText = lib.literalExpression "ai-cant-comment.packages.\${system}.default";
      description = "The ai-cant-comment package to use.";
    };

    settings = lib.mkOption {
      inherit (toml) type;
      default = { };
      example = lib.literalExpression ''
        {
          skip_repos = [ "~/src/github.com/me/dotfiles" ];
          allow_docstrings = true;
        }
      '';
      description = ''
        Global configuration written to {file}`$XDG_CONFIG_HOME/ai-cant-comment/config.toml`.
        A repository's own `.ai-cant-comment.toml` is layered on top of it.
        Run `ai-cant-comment print global-config` to see every key.
      '';
    };

    gitHooks.enable = lib.mkOption {
      type = lib.types.bool;
      default = true;
      description = ''
        Check every commit in every repository with a global git `pre-commit` hook
        (through `programs.git.hooks`, which sets `core.hooksPath`).
        The other hooks forward to each repository's own `.git/hooks`, so those keep working.
      '';
    };

    claudeCode.enable = lib.mkOption {
      type = lib.types.bool;
      default = hasClaudeCode && config.programs.claude-code.enable;
      defaultText = lib.literalExpression "config.programs.claude-code.enable";
      description = ''
        Add the Claude Code hooks to `programs.claude-code.settings`, and deny writes to the grant store
        from Claude Code's Bash sandbox (`sandbox.filesystem.denyWrite`), which takes effect once the sandbox is on.
      '';
    };
  };

  config = lib.mkIf cfg.enable (
    lib.mkMerge [
      {
        home.packages = [ cfg.package ];

        xdg.configFile."ai-cant-comment/config.toml" = lib.mkIf (cfg.settings != { }) {
          source = toml.generate "ai-cant-comment-config.toml" cfg.settings;
        };

        assertions = [
          {
            assertion = cfg.claudeCode.enable -> hasClaudeCode;
            message = "programs.ai-cant-comment.claudeCode.enable needs the programs.claude-code module from Home Manager.";
          }
        ];
      }

      (lib.mkIf cfg.gitHooks.enable {
        programs.git.hooks = lib.genAttrs generated.hookNames (
          name: if name == "pre-commit" then stub else lib.mkDefault stub
        );
      })

      (lib.optionalAttrs hasClaudeCode {
        programs.claude-code.settings = lib.mkIf cfg.claudeCode.enable {
          inherit (generated) hooks;
          sandbox.filesystem.denyWrite = [ "${config.xdg.stateHome}/ai-cant-comment" ];
        };
      })
    ]
  );
}
