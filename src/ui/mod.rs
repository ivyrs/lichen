//! The GPUI side: one window holding the wallpaper, a strip along the top
//! like bark's bar, and the login panel.

mod field;
mod screen;

use crate::auth::Transport;
use crate::config::Config;
use gpui::{
    App, AppContext, Bounds, Global, KeyBinding, WindowBackgroundAppearance, WindowBounds,
    WindowOptions, actions, px, size,
};

/// Everything the views read but never change.
pub struct Settings {
    pub config: Config,
    pub hostname: String,
    /// Running without greetd, against the simulated backend.
    pub preview: bool,
}

impl Global for Settings {}

actions!(
    lichen,
    [
        Submit,
        Cancel,
        FocusNext,
        FocusPrevious,
        NextSession,
        PreviousSession,
        Reboot,
        Shutdown,
    ]
);

fn bind_keys(cx: &mut App) {
    let root = Some("Lichen");
    let field = Some("LichenField");
    let sessions = Some("LichenSessions");
    cx.bind_keys([
        KeyBinding::new("enter", Submit, root),
        KeyBinding::new("escape", Cancel, root),
        KeyBinding::new("tab", FocusNext, root),
        KeyBinding::new("shift-tab", FocusPrevious, root),
        KeyBinding::new("f2", NextSession, root),
        KeyBinding::new("f11", Reboot, root),
        KeyBinding::new("f12", Shutdown, root),
        KeyBinding::new("backspace", field::Backspace, field),
        KeyBinding::new("delete", field::Delete, field),
        KeyBinding::new("left", field::Left, field),
        KeyBinding::new("right", field::Right, field),
        KeyBinding::new("home", field::Home, field),
        KeyBinding::new("end", field::End, field),
        KeyBinding::new("ctrl-a", field::Home, field),
        KeyBinding::new("ctrl-e", field::End, field),
        KeyBinding::new("ctrl-u", field::ClearLine, field),
        KeyBinding::new("left", PreviousSession, sessions),
        KeyBinding::new("up", PreviousSession, sessions),
        KeyBinding::new("right", NextSession, sessions),
        KeyBinding::new("down", NextSession, sessions),
    ]);
}

/// Opens the greeter's window. Under greetd it asks to be fullscreen (cage
/// makes it so anyway); the preview opens an ordinary window.
pub fn open(settings: Settings, transport: Box<dyn Transport>, cx: &mut App) {
    let preview = settings.preview;
    cx.set_global(settings);
    bind_keys(cx);

    let window_bounds = if preview {
        WindowBounds::Windowed(Bounds::centered(None, size(px(1280.), px(800.)), cx))
    } else {
        let display = cx.primary_display().map_or_else(
            || Bounds::centered(None, size(px(1920.), px(1080.)), cx),
            |display| display.bounds(),
        );
        WindowBounds::Fullscreen(display)
    };

    let options = WindowOptions {
        titlebar: None,
        window_bounds: Some(window_bounds),
        app_id: Some("lichen".to_owned()),
        window_background: WindowBackgroundAppearance::Opaque,
        focus: true,
        show: true,
        ..Default::default()
    };

    let window = cx.open_window(options, |window, cx| {
        cx.new(|cx| screen::LoginScreen::new(transport, window, cx))
    });
    cx.spawn(async move |cx| {
        if let Err(error) = window.await {
            eprintln!("lichen: couldn't open a window: {error:#}");
            cx.update(|cx| cx.quit());
        }
    })
    .detach();
}
