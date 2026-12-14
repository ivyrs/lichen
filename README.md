# lichen

A graphical greeter for [greetd](https://sr.ht/~kennylevinsen/greetd/),
written in Rust with GPUI. It is the login screen for the
[bark](https://github.com/ivyrs/bark) desktop shell: the same Solai Dusk
palette, Aporetic fonts, sharp corners and Bayer-dithered flow wallpaper,
drifting slowly behind a small login panel.

lichen runs as a native Wayland client inside [cage](https://github.com/cage-kiosk/cage).

## What it does

- Username, then whatever PAM asks: hidden prompts (passwords) show as
  squares, visible prompts (one-time codes) as text. Info and error
  messages from PAM appear under the fields.
- A wrong answer shows "Login incorrect" and asks again. Esc cancels the
  login at any point, including while greetd is still answering.
- Sessions come from `wayland-sessions` desktop entries; the chosen one is
  started through greetd with `XDG_SESSION_TYPE`, `XDG_SESSION_DESKTOP` and
  `XDG_CURRENT_DESKTOP` set.
- A strip along the top, like bark's bar, has the time and date, and
  Reboot and Shutdown buttons that need a second press within three
  seconds, as in bark's control centre.
- lichen never authenticates anyone itself, and never logs or stores what
  is typed into a prompt.

## Keys

| Key | Does |
|---|---|
| Enter | Start logging in, or send the answer |
| Tab, Shift+Tab | Move between user, prompt and session |
| ← → (on the session row), F2 | Change session |
| Esc | Cancel the login |
| Ctrl+U | Clear the field |
| F11, F12 | Reboot, shut down (press twice) |

## Trying it

```sh
nix develop
cargo run -- --preview
```

`--preview` opens an ordinary window in your current Wayland session and
talks to a simulated greetd instead of the real one:

- any user logs in with the password `lichen`;
- `otp` then shows an info message and asks for a visible code, `123456`;
- `expired` fails with a PAM account error after the password.

The power buttons only say what they would do.

To try it under real greetd and PAM without touching your machine, boot
the VM:

```sh
nix run .#vm
```

The user `lichen` is filled in; the password is `lichen`. Logging in opens
a terminal (foot in cage). The VM has no GPU acceleration, so its only
renderer is a software one. niri won't use a software renderer: it is in
the session list (F2), but it shows a black screen in the VM.

## Building

```sh
nix build            # the package, for x86_64-linux or aarch64-linux
nix flake check      # unit tests, plus a VM that logs in through greetd
```

Without Nix you need Rust 1.100 or later, plus the Wayland, xkbcommon,
Vulkan, fontconfig and freetype development libraries:

```sh
cargo build --release --locked
```

Before sending a change:

```sh
cargo fmt --check
cargo clippy --all-targets
cargo test
```

`cargo test wallpaper::tests::preview_png -- --ignored` writes the default
wallpaper to `$TMPDIR/lichen-wallpaper-preview.png`.

## NixOS

The flake's module runs lichen in cage under greetd:

```nix
{
  inputs.lichen.url = "github:ivyrs/lichen";

  outputs = { nixpkgs, lichen, ... }: {
    nixosConfigurations.host = nixpkgs.lib.nixosSystem {
      modules = [
        lichen.nixosModules.default
        {
          programs.lichen = {
            enable = true;
            settings = {
              login.user = "ivy";
              login.session = "niri";
              wallpaper.palette = "ramp";
            };
          };
        }
      ];
    };
  };
}
```

`programs.lichen.enable` turns on `services.greetd` with lichen as its
default session, installs the Aporetic fonts and enables
`hardware.graphics`. The other options:

- `settings`: the config below, written to the Nix store and passed with
  `--config`. `sessions.directories` defaults to the system's Wayland
  sessions (`services.displayManager.sessionData`).
- `cageArgs`: defaults to `[ "-s" ]` (allow VT switching). Add
  `"-m" "last"` to show the greeter on one output only.
- `fonts`, `package`, `cagePackage`.

cage takes the keyboard layout from `services.xserver.xkb`.

The greeter runs as greetd's `greeter` user. It reads only its config, the
session entries and, for the `photos` wallpaper, a directory you name; it
never needs anyone's home directory.

## Configuration

lichen reads `--config <path>`, or `/etc/lichen/config.toml`. Every key is
optional, and a missing file means the defaults. Unknown keys are errors;
a config with an error is reported on stderr and ignored, so a typo cannot
lock you out.

```toml
[login]
user = "ivy"            # filled in at start; the password prompt opens straight away
session = "niri"        # desktop entry id or name

[sessions]
directories = ["/run/current-system/sw/share/wayland-sessions"]
# default: wayland-sessions under each $XDG_DATA_DIRS entry

[wallpaper]             # bark's keys, minus interval
source = "flow"         # "flow", "blobs", "photos" (needs directory) or "none"
directory = "/etc/lichen/wallpapers"
cell = 4                # dither cell, in logical pixels
palette = "duotone"     # canvas and accent, or "ramp" for the theme's ramp
brightness = -0.45      # added after contrast, -1.0 to 1.0
contrast = 0.5
scale = 3.0             # about how many large features span the longer side
drift = 30.0            # cells a minute; 0 keeps it still (0 to 600)
steps = 6               # frames a second while drifting (1 to 30)
morph = 0.3             # how much the shapes change as they drift (0 to 2)

[fonts]
sans = "Aporetic Sans"
mono = "Aporetic Sans Mono"

[clock]                 # strftime, as jiff reads it
time = "%H:%M"
date = "%a %-d %b"

[theme]                 # Solai Dusk; any colour can be replaced
canvas = "#141316"
panel = "#252427"
raised = "#373639"
hairline = "#2c2b2f"
border = "#4a494c"
strong = "#88878a"
text = "#cbcace"
emphasis = "#e3e2e6"
muted = "#9e9da0"
accent = "#a194d8"
highlight = "#e7daff"
danger = "#ff9285"
ramp = ["#141316", "#25222d", "#484359", "#5a5477", "#a194d8", "#e7daff"]

[power]                 # run without a shell
reboot = ["systemctl", "reboot"]
shutdown = ["systemctl", "poweroff"]
```

## How it is put together

See [docs/architecture.md](docs/architecture.md).

## Licence

GPL-3.0-only, like bark.
