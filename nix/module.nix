# programs.lichen: greetd runs lichen inside cage on VT1.
{ packageFor }:
{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.programs.lichen;
  settingsFormat = pkgs.formats.toml { };
  configFile = settingsFormat.generate "lichen.toml" cfg.settings;
  xkb = config.services.xserver.xkb;

  # cage reads the keyboard layout from the environment; lichen gets its
  # keymap from cage.
  greeter = pkgs.writeShellScript "lichen-greeter" ''
    export XKB_DEFAULT_LAYOUT=${lib.escapeShellArg xkb.layout}
    export XKB_DEFAULT_VARIANT=${lib.escapeShellArg xkb.variant}
    export XKB_DEFAULT_OPTIONS=${lib.escapeShellArg xkb.options}
    exec ${lib.getExe cfg.cagePackage} ${lib.escapeShellArgs cfg.cageArgs} -- \
      ${lib.getExe cfg.package} --config ${configFile}
  '';
in
{
  options.programs.lichen = {
    enable = lib.mkEnableOption "lichen, a graphical greetd greeter, running in cage";

    package = lib.mkOption {
      type = lib.types.package;
      default = packageFor pkgs;
      defaultText = lib.literalMD "lichen from this flake";
      description = "The lichen package to run.";
    };

    cagePackage = lib.mkPackageOption pkgs "cage" { };

    cageArgs = lib.mkOption {
      type = lib.types.listOf lib.types.str;
      default = [ "-s" ];
      example = [
        "-s"
        "-m"
        "last"
      ];
      description = ''
        Arguments for cage. `-s` allows switching VTs from the greeter;
        `-m last` shows it on the last connected output only.
      '';
    };

    fonts = lib.mkOption {
      type = lib.types.listOf lib.types.package;
      default = [ pkgs.aporetic ];
      defaultText = lib.literalExpression "[ pkgs.aporetic ]";
      description = "Fonts installed system-wide so the greeter can use them.";
    };

    settings = lib.mkOption {
      type = settingsFormat.type;
      default = { };
      example = lib.literalExpression ''
        {
          login.user = "ivy";
          login.session = "niri";
          wallpaper = {
            source = "flow";
            palette = "ramp";
            drift = 20.0;
          };
          clock.date = "%A %-d %B";
          theme.accent = "#a194d8";
        }
      '';
      description = ''
        lichen's configuration, written to a TOML file in the store and
        passed with `--config`. Every key is optional; see lichen's README
        for the tables. `sessions.directories` defaults to the system's
        Wayland sessions.
      '';
    };
  };

  config = lib.mkIf cfg.enable {
    programs.lichen.settings.sessions.directories = lib.mkDefault [
      "${config.services.displayManager.sessionData.desktops}/share/wayland-sessions"
    ];

    services.greetd = {
      enable = true;
      settings.default_session.command = "${greeter}";
    };

    fonts.packages = cfg.fonts;
    # GPUI renders with Vulkan (or GL); mesa's software drivers cover
    # machines without a GPU.
    hardware.graphics.enable = lib.mkDefault true;
  };
}
