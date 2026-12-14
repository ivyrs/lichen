# A throwaway machine for trying lichen under real greetd, PAM and cage:
# `nix run .#vm`. The user `lichen` is filled in; the password is `lichen`.
{
  lib,
  pkgs,
  modulesPath,
  ...
}:
let
  # A session that needs nothing but software rendering: a terminal in cage.
  terminal =
    (pkgs.writeTextDir "share/wayland-sessions/terminal.desktop" ''
      [Desktop Entry]
      Name=Terminal
      Comment=foot in cage
      Exec=${lib.getExe pkgs.cage} -- ${lib.getExe pkgs.foot}
      Type=Application
    '').overrideAttrs
      { passthru.providedSessions = [ "terminal" ]; };
in
{
  imports = [ "${modulesPath}/virtualisation/qemu-vm.nix" ];

  system.stateVersion = lib.trivial.release;
  networking.hostName = "lichen-vm";

  programs.lichen = {
    enable = true;
    settings.login = {
      user = "lichen";
      # The VM renders in software, which niri refuses; foot in cage copes.
      session = "terminal";
    };
  };

  # Selectable with F2, but it only draws with a virgl GPU (see README).
  programs.niri.enable = true;
  services.displayManager.sessionPackages = [ terminal ];
  environment.systemPackages = [ pkgs.foot ];

  users.users.lichen = {
    isNormalUser = true;
    initialPassword = "lichen";
    extraGroups = [ "wheel" ];
  };
  security.sudo.wheelNeedsPassword = false;

  virtualisation = {
    memorySize = 4096;
    cores = 4;
    # A display for cage; the guest renders in software.
    qemu.options = lib.optional pkgs.stdenv.hostPlatform.isx86 "-vga none" ++ [
      "-device virtio-gpu-pci"
    ];
  };
}
