# Logs in through real greetd, PAM and cage by typing into the greeter.
{
  pkgs,
  module,
}:
let
  # A session that writes its environment where the test can read it.
  marker =
    (pkgs.writeTextDir "share/wayland-sessions/marker.desktop" ''
      [Desktop Entry]
      Name=Marker
      Exec=${pkgs.writeShellScript "marker-session" ''
        env > /tmp/marker-session
        exec sleep infinity
      ''}
      Type=Application
      DesktopNames=Marker;Test
    '').overrideAttrs
      { passthru.providedSessions = [ "marker" ]; };
in
pkgs.testers.runNixOSTest {
  name = "lichen";

  nodes.machine =
    { lib, ... }:
    {
      imports = [ module ];

      programs.lichen = {
        enable = true;
        settings.login.session = "marker";
      };
      services.displayManager.sessionPackages = [ marker ];

      users.users.alice = {
        isNormalUser = true;
        initialPassword = "correct horse";
      };

      virtualisation = {
        memorySize = 2048;
        # The test driver already adds a virtio GPU on aarch64.
        qemu.options = lib.optionals pkgs.stdenv.hostPlatform.isx86 [
          "-vga none"
          "-device virtio-gpu-pci"
        ];
      };
    };

  testScript = ''
    machine.wait_for_unit("greetd.service")
    machine.wait_until_succeeds("pgrep -x lichen")
    # Let the first frame render and the wallpaper dissolve in.
    machine.sleep(10)
    machine.screenshot("greeter")

    with subtest("a wrong password is refused and asked for again"):
        machine.send_chars("alice\n")
        machine.sleep(3)
        machine.send_chars("wrong\n")
        # pam_faildelay, then the prompt comes back.
        machine.sleep(6)
        machine.screenshot("incorrect")
        machine.succeed("pgrep -x lichen")
        machine.fail("test -e /tmp/marker-session")

    with subtest("the right password starts the selected session"):
        machine.send_chars("correct horse\n")
        machine.wait_for_file("/tmp/marker-session")
        machine.succeed("test \"$(stat -c %U /tmp/marker-session)\" = alice")
        machine.succeed("grep -x XDG_SESSION_TYPE=wayland /tmp/marker-session")
        machine.succeed("grep -x XDG_SESSION_DESKTOP=marker /tmp/marker-session")
        machine.succeed("grep -x XDG_CURRENT_DESKTOP=Marker:Test /tmp/marker-session")
        # The greeter is gone and the session belongs to alice.
        machine.wait_until_fails("pgrep -x lichen")
        machine.succeed("loginctl list-sessions --no-legend | grep alice")
  '';
}
