# Architecture

lichen is one binary with one window. Most of it is plain Rust that knows
nothing about GPUI, so it can be tested without a display; the GPUI part
is a thin layer that renders state and moves events in.

```
main.rs ── config ── theme
   │
   ├── auth/ ─────────── Conversation (state machine)
   │     ├── greetd.rs   Transport over $GREETD_SOCK
   │     └── simulated.rs Transport for --preview and tests
   │
   ├── sessions.rs       desktop entries → command + environment
   ├── state.rs          Greeter: sessions, focus order, power buttons, notices
   ├── clock.rs, power.rs
   │
   ├── wallpaper.rs, dither.rs   pixels, GPUI-free (from bark)
   ├── backdrop.rs               wallpaper rendering and drift (GPUI)
   └── ui/
         ├── mod.rs     Settings global, actions, key bindings, the window
         ├── screen.rs  LoginScreen: drives auth, renders strip and panel
         └── field.rs   single-line text field (GPUI input handler)
```

## Authentication

`auth::Conversation` is a state machine over greetd's IPC messages. It does
no IO. The caller asks it for a request (`begin`, `answer`, `start`,
`cancel`) and feeds it each response with `handle`, which returns what to
do next:

- `Send(request)`: send this now without asking the user. Used to
  acknowledge PAM info and error messages, and to cancel after an error.
- `Wait`: a question is waiting for the user, or the login is over.
- `Launch`: authenticated; call `start` with the session's command.
- `Exit`: the session is scheduled; exit so greetd can start it.

States are `Idle`, `Waiting(pending)`, `Asking(question)`, `Authenticated`
and `Started`. A few rules follow from greetd's protocol and its source:

- Every error is followed by `cancel_session`, and its result ignored, so
  nothing half-configured is left behind.
- An `auth_error` in answer to a question asks for the same user again
  (`CreateSession`) and keeps "Login incorrect" on screen. Other errors end
  the login, so a failure to start cannot loop.
- Cancelling while a request is with greetd is remembered; the cancel goes
  out when the response comes back. A `start_session` in flight cannot be
  cancelled.
- greetd joins `cmd` with spaces and runs it with `/bin/sh -c`, so
  `sessions` quotes each argument for the shell.

lichen never answers a question on its own. A configured user only fills
in the username and starts the conversation; the password is always
typed.

A `Transport` carries one request and returns the response. `Greetd`
connects to `$GREETD_SOCK` lazily and again after a failure. `Simulated`
implements greetd's behaviour (one login at a time, questions in order,
errors that end the login) with a few test accounts; the preview and the
tests use it. The UI runs each round trip on GPUI's background executor.

Answers travel as `auth::Secret`, which prints as `Secret(..)` and wipes
its bytes when dropped. The text field wipes its buffer whenever text is
replaced or cleared, and the request carrying an answer is wiped after it
is sent. Copies made while serialising the request are out of reach; this
is best effort without `unsafe`.

## State and UI

`state::Greeter` holds what is not the conversation: the session list and
selection, the tab order (the prompt row is skipped while nothing is
asked), bark's two-press `Arm` for the power buttons, and lichen's own
notices.

`ui::screen::LoginScreen` is the only view with logic. It owns the
`Greeter`, two `TextField`s and the `Backdrop`, translates actions (Enter,
Esc, Tab, F2, F11, F12) into calls on the state, and renders:

- the strip: clock, preview marker, power buttons (bark's bar, 32px);
- the panel: 384px wide like bark's control centre, a header with the
  hostname, three rows with bark's accent edge on the focused one, a
  feedback line and key hints.

`TextField` implements GPUI's `EntityInputHandler`, so typed text comes
through the platform's input handling (xkb compose, input methods) rather
than raw key events. A masked field paints one square per grapheme and
refuses to hand its text back to an input method.

## Wallpaper

`wallpaper.rs` and `dither.rs` are bark's, unchanged apart from the
palette lookup moving out of `wallpaper.rs` and the GPUI elements leaving
`dither.rs`. The pipeline is: a light-to-dark field (flow lines, noise
blobs or a photo) over a grid of cells, brightness and contrast, Bayer
dithering into palette indices, and expansion into BGRA pixels.

`backdrop.rs` is bark's backdrop reduced to one element in one window. It
renders at the window's physical size on the background executor,
dissolves the first frame in from the bare canvas in Bayer order, then
drifts generated wallpapers a few frames a second. A frame is never queued
behind another, and a resize re-renders.

## Sharing code with bark

These parts could move into a crate both projects use, without changes to
their logic:

- `dither.rs` (thresholds and levels; bark keeps its GPUI meter and slider
  elements on top);
- `wallpaper.rs` (it now depends only on `dither` and `image`);
- the Solai Dusk constants in `theme.rs`.

What would still differ is the window side (`backdrop.rs`): bark has a
layer-shell surface per output with a wallpaper timer, lichen one element.
The crate would want a `Palette` that takes a slice of colours rather
than bark's config enum, which is how lichen already calls it. Bark is
untouched here.

## Configuration and sessions

`config.rs` deserialises the TOML with serde, with `deny_unknown_fields`
on every table, then clamps wallpaper values the way bark does and checks
the clock formats. `main.rs` falls back to the defaults if the file is
broken. Colours are `#rrggbb` strings parsed into the `0xRRGGBB` values
GPUI's `rgb` takes.

`sessions.rs` reads `*.desktop` files from the configured directories, or
`wayland-sessions` under `$XDG_DATA_DIRS`. The first entry with an id
wins. `Hidden` and `NoDisplay` entries are skipped, as are entries whose
absolute `TryExec` is missing. A relative `TryExec` is not checked: the
greeter's `PATH` is not the user's. `Exec` follows the spec's quoting rules
and drops field codes.

## Tests

- `auth/tests.rs`: every state transition, plus whole conversations
  against `Simulated` (success, retry, second factor, account errors,
  cancelling).
- `wallpaper.rs`, `dither.rs`: bark's tests, including the pinned noise
  values and drift continuity.
- `config.rs`, `sessions.rs`, `state.rs`, `ui/field.rs`, `backdrop.rs`:
  parsing, clamping, quoting, tab order, text editing, frame timing.
- `nix/test.nix` (`nix flake check`): a NixOS VM with greetd, PAM, cage and
  lichen. It types a wrong password, then the right one, and checks that
  the selected session runs as the user with the session environment set.
