//! The login screen: drives the conversation with greetd and renders the
//! strip, the panel and the wallpaper behind them.

use super::field::TextField;
use super::{
    Cancel, FocusNext, FocusPrevious, NextSession, PreviousSession, Reboot, Settings, Shutdown,
    Submit,
};
use crate::auth::{Next, Request, State, Tone, Transport, TransportError, wipe_request};
use crate::backdrop::Backdrop;
use crate::state::{Field, Greeter, Power};
use crate::theme::Theme;
use crate::{clock, power, sessions};
use gpui::{
    AnyElement, App, AppContext, Context, Entity, FocusHandle, Focusable, InteractiveElement,
    IntoElement, MouseButton, MouseDownEvent, ParentElement, Render, Styled, Task, Window, div,
    prelude::FluentBuilder, px, rgb,
};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The login panel's width in logical pixels: bark's control centre's.
const PANEL_WIDTH: f32 = 384.0;
/// The strip along the top: bark's bar height.
const STRIP_HEIGHT: f32 = 32.0;
const ROW_HEIGHT: f32 = 36.0;
const LABEL_WIDTH: f32 = 116.0;
/// Feedback lines kept on screen; older ones scroll away.
const FEEDBACK_LINES: usize = 3;

pub struct LoginScreen {
    greeter: Greeter,
    transport: Arc<Mutex<Box<dyn Transport>>>,
    username: Entity<TextField>,
    answer: Entity<TextField>,
    session_focus: FocusHandle,
    backdrop: Entity<Backdrop>,
    /// The request with greetd; dropping it would orphan the response.
    in_flight: Option<Task<()>>,
    /// Ticks the clock and disarms the power buttons on time.
    _ticker: Task<()>,
}

impl LoginScreen {
    pub fn new(transport: Box<dyn Transport>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let settings = cx.global::<Settings>();
        let session_dirs = if settings.config.sessions.directories.is_empty() {
            sessions::default_directories()
        } else {
            settings.config.sessions.directories.clone()
        };
        let login = settings.config.login.clone();
        let greeter = Greeter::new(sessions::discover(&session_dirs), login.session.as_deref());

        let username = cx.new(|cx| TextField::new("username", cx));
        let answer = cx.new(|cx| TextField::new("", cx));
        let ticker = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        });

        let mut screen = Self {
            greeter,
            transport: Arc::new(Mutex::new(transport)),
            username,
            answer,
            session_focus: cx.focus_handle(),
            backdrop: cx.new(Backdrop::new),
            in_flight: None,
            _ticker: ticker,
        };

        // A configured user goes straight to the password.
        match login.user.filter(|user| !user.trim().is_empty()) {
            Some(user) => {
                screen
                    .username
                    .update(cx, |field, cx| field.set_text(&user, cx));
                screen.focus(Field::Answer, window, cx);
                screen.begin(window, cx);
            }
            None => screen.focus(Field::Username, window, cx),
        }
        screen
    }

    fn asking(&self) -> bool {
        self.greeter.conversation.question().is_some()
    }

    fn handle(&self, field: Field, cx: &App) -> FocusHandle {
        match field {
            Field::Username => self.username.focus_handle(cx),
            Field::Answer => self.answer.focus_handle(cx),
            Field::Session => self.session_focus.clone(),
        }
    }

    fn focused(&self, window: &Window, cx: &App) -> Field {
        [Field::Answer, Field::Session]
            .into_iter()
            .find(|field| self.handle(*field, cx).is_focused(window))
            .unwrap_or(Field::Username)
    }

    fn focus(&self, field: Field, window: &mut Window, cx: &mut App) {
        // Nothing to type into until greetd asks.
        let field = if field == Field::Answer && !self.asking() {
            Field::Username
        } else {
            field
        };
        window.focus(&self.handle(field, cx), cx);
    }

    /// Starts a login as whoever is in the username field.
    fn begin(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.greeter.clear_notice();
        if self.greeter.session().is_none() {
            return;
        }
        let username = self.username.read(cx).text().to_owned();
        self.answer.update(cx, TextField::clear);
        if let Some(request) = self.greeter.conversation.begin(&username) {
            self.send(request, window, cx);
        }
    }

    /// Sends `request` to greetd off the main thread, then handles the
    /// response. The conversation allows one request at a time.
    fn send(&mut self, mut request: Request, window: &mut Window, cx: &mut Context<Self>) {
        let transport = self.transport.clone();
        let response = cx.background_spawn(async move {
            let response = match transport.lock() {
                Ok(mut transport) => transport.roundtrip(&request),
                Err(_) => Err(TransportError("the connection is unusable".to_owned())),
            };
            wipe_request(&mut request);
            response
        });
        self.in_flight = Some(cx.spawn_in(window, async move |this, cx| {
            let response = response.await;
            this.update_in(cx, |this, window, cx| this.receive(response, window, cx))
                .ok();
        }));
        cx.notify();
    }

    fn receive(
        &mut self,
        response: Result<crate::auth::Response, TransportError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.in_flight = None;
        let next = match response {
            Ok(response) => self.greeter.conversation.handle(response),
            Err(error) => {
                eprintln!("lichen: greetd: {error}");
                self.greeter.conversation.lost(&error);
                Next::Wait
            }
        };

        match next {
            Next::Send(request) => self.send(request, window, cx),
            Next::Wait => {
                let question = self.greeter.conversation.question().cloned();
                match question {
                    Some(question) => {
                        self.answer.update(cx, |field, cx| {
                            field.clear(cx);
                            field.set_masked(question.secret, cx);
                        });
                        self.focus(Field::Answer, window, cx);
                    }
                    None => {
                        if self.focused(window, cx) == Field::Answer {
                            self.focus(Field::Username, window, cx);
                        }
                    }
                }
            }
            Next::Launch => self.launch(window, cx),
            Next::Exit => {
                // greetd starts the session once the greeter is gone.
                cx.quit();
            }
        }
        cx.notify();
    }

    fn launch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let request = self
            .greeter
            .session()
            .map(sessions::Session::launch)
            .and_then(|(cmd, env)| self.greeter.conversation.start(cmd, env));
        match request.or_else(|| self.greeter.conversation.cancel()) {
            Some(request) => self.send(request, window, cx),
            None => cx.notify(),
        }
    }

    fn submit(&mut self, _: &Submit, window: &mut Window, cx: &mut Context<Self>) {
        if self.greeter.conversation.is_busy() {
            return;
        }
        let field = self.focused(window, cx);
        if self.asking() && field != Field::Username {
            if field == Field::Session {
                self.focus(Field::Answer, window, cx);
                return;
            }
            let answer = self.answer.update(cx, TextField::take_secret);
            if let Some(request) = self.greeter.conversation.answer(answer) {
                self.send(request, window, cx);
            }
        } else if self.username.read(cx).text().trim().is_empty() {
            self.focus(Field::Username, window, cx);
        } else {
            self.begin(window, cx);
        }
    }

    fn cancel(&mut self, _: &Cancel, window: &mut Window, cx: &mut Context<Self>) {
        self.greeter.reboot.disarm();
        self.greeter.shutdown.disarm();
        self.answer.update(cx, TextField::clear);
        if let Some(request) = self.greeter.conversation.cancel() {
            self.send(request, window, cx);
        }
        self.focus(Field::Username, window, cx);
        cx.notify();
    }

    fn focus_next(&mut self, _: &FocusNext, window: &mut Window, cx: &mut Context<Self>) {
        let next = self.focused(window, cx).next(self.asking());
        self.focus(next, window, cx);
        cx.notify();
    }

    fn focus_previous(&mut self, _: &FocusPrevious, window: &mut Window, cx: &mut Context<Self>) {
        let previous = self.focused(window, cx).previous(self.asking());
        self.focus(previous, window, cx);
        cx.notify();
    }

    fn next_session(&mut self, _: &NextSession, _: &mut Window, cx: &mut Context<Self>) {
        self.greeter.cycle_session(1);
        cx.notify();
    }

    fn previous_session(&mut self, _: &PreviousSession, _: &mut Window, cx: &mut Context<Self>) {
        self.greeter.cycle_session(-1);
        cx.notify();
    }

    fn reboot(&mut self, _: &Reboot, _: &mut Window, cx: &mut Context<Self>) {
        self.power(Power::Reboot, cx);
    }

    fn shutdown(&mut self, _: &Shutdown, _: &mut Window, cx: &mut Context<Self>) {
        self.power(Power::Shutdown, cx);
    }

    /// Arms a power button, or runs its command when already armed.
    fn power(&mut self, action: Power, cx: &mut Context<Self>) {
        cx.notify();
        if !self.greeter.press_power(action, Instant::now()) {
            return;
        }
        let settings = cx.global::<Settings>();
        let (verb, command) = match action {
            Power::Reboot => ("Rebooting", settings.config.power.reboot.clone()),
            Power::Shutdown => ("Shutting down", settings.config.power.shutdown.clone()),
        };
        if settings.preview {
            self.greeter.notify(
                Tone::Info,
                format!("{verb} (not really: this is a preview)"),
            );
            return;
        }

        self.greeter.notify(Tone::Info, format!("{verb}…"));
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move { power::run(&command) })
                .await;
            if let Err(error) = result {
                eprintln!("lichen: {verb}: {error}");
                this.update(cx, |this, cx| {
                    this.greeter.notify(Tone::Error, error);
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    /// The clock, the hostname and the power buttons, like bark's bar.
    fn strip(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let settings = cx.global::<Settings>();
        let now = jiff::Zoned::now();
        let time = clock::format(&now, &settings.config.clock.time);
        let date = clock::format(&now, &settings.config.clock.date);
        let preview = settings.preview;
        let instant = Instant::now();
        let (reboot_armed, shutdown_armed) = (
            self.greeter.reboot.is_armed(instant),
            self.greeter.shutdown.is_armed(instant),
        );

        let button = |label: &'static str, key: &'static str, colour: u32, armed: bool| {
            let (text, fg, bg) = if armed {
                ("Confirm?", theme.canvas, Some(theme.danger))
            } else {
                (label, colour, None)
            };
            let raised = theme.panel;
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .h_full()
                .px(px(10.))
                .text_color(rgb(fg))
                .when_some(bg, |this, bg| this.bg(rgb(bg)))
                .when(!armed, |this| {
                    this.hover(move |style| style.bg(rgb(raised)))
                })
                .child(text)
                .child(
                    div()
                        .text_size(px(10.))
                        .text_color(rgb(if armed { theme.canvas } else { theme.strong }))
                        .child(key),
                )
        };

        div()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .h(px(STRIP_HEIGHT))
            .flex()
            .items_center()
            .pl(px(16.))
            .bg(rgb(theme.canvas))
            .border_b_1()
            .border_color(rgb(theme.hairline))
            .child(
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().text_color(rgb(theme.emphasis)).child(time))
                    .child(
                        div()
                            .text_color(rgb(theme.muted))
                            .text_size(px(11.))
                            .child(date),
                    ),
            )
            .children(preview.then(|| {
                div()
                    .text_size(px(11.))
                    .text_color(rgb(theme.accent))
                    .child("preview")
            }))
            .child(
                div()
                    .flex_1()
                    .h_full()
                    .flex()
                    .justify_end()
                    .text_size(px(12.))
                    .child(
                        button("Reboot", "F11", theme.text, reboot_armed)
                            .border_l_1()
                            .border_color(rgb(theme.hairline))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _: &MouseDownEvent, _, cx| {
                                    this.power(Power::Reboot, cx);
                                }),
                            ),
                    )
                    .child(
                        button("Shutdown", "F12", theme.danger, shutdown_armed)
                            .border_l_1()
                            .border_color(rgb(theme.hairline))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _: &MouseDownEvent, _, cx| {
                                    this.power(Power::Shutdown, cx);
                                }),
                            ),
                    ),
            )
            .into_any_element()
    }

    /// One labelled row of the panel; the focused row gets bark's accent
    /// edge and a raised background.
    fn row(
        &self,
        field: Field,
        label: String,
        content: AnyElement,
        enabled: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.global::<Settings>().config.theme.clone();
        let focused = enabled && self.handle(field, cx).is_focused(window);
        let label_colour = match (focused, enabled) {
            (true, _) => theme.accent,
            (false, true) => theme.muted,
            (false, false) => theme.border,
        };
        div()
            .h(px(ROW_HEIGHT))
            .flex()
            .items_center()
            .px(px(14.))
            .border_l_2()
            .border_color(rgb(if focused { theme.accent } else { theme.canvas }))
            .when(focused, |this| this.bg(rgb(theme.panel)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                    this.focus(field, window, cx);
                    cx.notify();
                }),
            )
            .child(
                div()
                    .w(px(LABEL_WIDTH))
                    .flex_none()
                    .text_size(px(11.))
                    .text_color(rgb(label_colour))
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .text_ellipsis()
                    .child(label),
            )
            .child(content)
            .into_any_element()
    }

    fn session_selector(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let name = self
            .greeter
            .session()
            .map_or_else(|| "none found".to_owned(), |session| session.name.clone());
        let many = self.greeter.session_count() > 1;
        let arrow = |glyph: &'static str, step: isize, cx: &mut Context<Self>| {
            div()
                .px(px(6.))
                .text_color(rgb(if many { theme.strong } else { theme.border }))
                .hover(|style| style.text_color(rgb(theme.accent)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        this.greeter.cycle_session(step);
                        window.focus(&this.session_focus, cx);
                        cx.notify();
                    }),
                )
                .child(glyph)
        };

        div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .key_context("LichenSessions")
            .track_focus(&self.session_focus)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_color(rgb(if self.greeter.session().is_some() {
                        theme.text
                    } else {
                        theme.danger
                    }))
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .text_ellipsis()
                    .child(name),
            )
            .child(arrow("‹", -1, cx))
            .child(arrow("›", 1, cx))
            .into_any_element()
    }

    /// The feedback line: PAM's messages and lichen's notices, or what is
    /// happening, or what Enter will do.
    fn feedback(&self, theme: &Theme) -> AnyElement {
        let messages = self.greeter.feedback();
        let conversation = &self.greeter.conversation;
        let status = match conversation.state() {
            State::Waiting(crate::auth::Pending::Start) | State::Started => {
                Some("Starting session…")
            }
            State::Waiting(_) => Some("Authenticating…"),
            _ => None,
        };

        let lines: Vec<(u32, String)> = if messages.is_empty() {
            let hint = status.unwrap_or(if conversation.question().is_some() {
                "Enter to log in"
            } else {
                "Enter to continue"
            });
            let colour = if status.is_some() {
                theme.text
            } else {
                theme.strong
            };
            vec![(colour, hint.to_owned())]
        } else {
            let skip = messages.len().saturating_sub(FEEDBACK_LINES);
            messages[skip..]
                .iter()
                .map(|message| {
                    let colour = match message.tone {
                        Tone::Info => theme.text,
                        Tone::Error => theme.danger,
                    };
                    (colour, message.text.clone())
                })
                .collect()
        };
        let edge = if messages.iter().any(|m| m.tone == Tone::Error) {
            theme.danger
        } else if status.is_some() || !messages.is_empty() {
            theme.accent
        } else {
            theme.canvas
        };

        div()
            .border_t_1()
            .border_color(rgb(theme.hairline))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .px(px(14.))
                    .py(px(10.))
                    .min_h(px(ROW_HEIGHT))
                    .justify_center()
                    .border_l_2()
                    .border_color(rgb(edge))
                    .text_size(px(12.))
                    .children(
                        lines
                            .into_iter()
                            .map(|(colour, text)| div().text_color(rgb(colour)).child(text)),
                    ),
            )
            .into_any_element()
    }

    fn panel(&self, theme: &Theme, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let settings = cx.global::<Settings>();
        let hostname = settings.hostname.clone();
        let sans = settings.config.fonts.sans.clone();
        let question = self.greeter.conversation.question().cloned();
        let answer_label = question.as_ref().map_or_else(
            || "password".to_owned(),
            |question| prompt_label(&question.text),
        );

        let username = self.row(
            Field::Username,
            "user".to_owned(),
            self.username.clone().into_any_element(),
            true,
            window,
            cx,
        );
        let answer = self.row(
            Field::Answer,
            answer_label,
            self.answer.clone().into_any_element(),
            question.is_some(),
            window,
            cx,
        );
        let session = self.session_selector(theme, cx);
        let session = self.row(
            Field::Session,
            "session".to_owned(),
            session,
            true,
            window,
            cx,
        );

        div()
            .w(px(PANEL_WIDTH))
            .flex()
            .flex_col()
            .bg(rgb(theme.canvas))
            .border_1()
            .border_color(rgb(theme.border))
            .child(
                div()
                    .flex()
                    .justify_between()
                    .items_center()
                    .px(px(16.))
                    .py(px(12.))
                    .border_b_1()
                    .border_color(rgb(theme.hairline))
                    .child(
                        div()
                            .font_family(sans)
                            .text_size(px(14.))
                            .text_color(rgb(theme.emphasis))
                            .child("Log in"),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(theme.muted))
                            .child(hostname),
                    ),
            )
            .child(
                div()
                    .py(px(6.))
                    .child(username)
                    .child(answer)
                    .child(session),
            )
            .child(self.feedback(theme))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(14.))
                    .px(px(16.))
                    .py(px(8.))
                    .border_t_1()
                    .border_color(rgb(theme.hairline))
                    .text_size(px(11.))
                    .text_color(rgb(theme.strong))
                    .child(key_hint("Tab", "Next", theme))
                    .child(key_hint("F2", "Session", theme))
                    .child(key_hint("Esc", "Cancel", theme)),
            )
            .into_any_element()
    }
}

/// PAM's prompt as a row label: `Password: ` becomes `password`.
fn prompt_label(prompt: &str) -> String {
    let label = prompt.trim().trim_end_matches(':').trim();
    if label.is_empty() {
        "answer".to_owned()
    } else {
        label.to_lowercase()
    }
}

fn key_hint(key: &'static str, action: &'static str, theme: &Theme) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap(px(4.))
        .child(
            div()
                .px(px(4.))
                .py(px(1.))
                .bg(rgb(theme.panel))
                .border_1()
                .border_color(rgb(theme.hairline))
                .text_color(rgb(theme.muted))
                .child(key),
        )
        .child(action)
}

impl Render for LoginScreen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.global::<Settings>().config.theme.clone();
        let mono = cx.global::<Settings>().config.fonts.mono.clone();
        let strip = self.strip(&theme, cx);
        let panel = self.panel(&theme, window, cx);

        div()
            .size_full()
            .relative()
            .key_context("Lichen")
            .on_action(cx.listener(Self::submit))
            .on_action(cx.listener(Self::cancel))
            .on_action(cx.listener(Self::focus_next))
            .on_action(cx.listener(Self::focus_previous))
            .on_action(cx.listener(Self::next_session))
            .on_action(cx.listener(Self::previous_session))
            .on_action(cx.listener(Self::reboot))
            .on_action(cx.listener(Self::shutdown))
            .bg(rgb(theme.canvas))
            .font_family(mono)
            .text_size(px(13.))
            .line_height(px(18.))
            .text_color(rgb(theme.text))
            .child(div().absolute().size_full().child(self.backdrop.clone()))
            .child(strip)
            .child(
                div()
                    .absolute()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(panel),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompts_become_labels() {
        assert_eq!(prompt_label("Password: "), "password");
        assert_eq!(prompt_label("Verification code:"), "verification code");
        assert_eq!(prompt_label(" : "), "answer");
    }
}
