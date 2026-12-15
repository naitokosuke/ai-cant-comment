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
  hasClaudeCode = options ? programs && options.programs ? claude-code;
in
{
  imports = [
    (lib.mkRemovedOptionModule [
      "programs"
      "ai-cant-comment"
      "gitHooks"
      "enable"
    ] "ai-cant-comment no longer installs git hooks; it only runs as Claude Code hooks.")
  ];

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
        Configuration written to {file}`$XDG_CONFIG_HOME/ai-cant-comment/config.toml`,
        the only configuration file ai-cant-comment reads.
        Run `ai-cant-comment print global-config` to see every key.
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

      (lib.optionalAttrs hasClaudeCode {
        programs.claude-code.settings = lib.mkIf cfg.claudeCode.enable {
          inherit (generated) hooks;
          sandbox.filesystem.denyWrite = [ "${config.xdg.stateHome}/ai-cant-comment" ];
        };
      })
    ]
  );
}
