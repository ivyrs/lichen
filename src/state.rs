//! The greeter's state outside the conversation: sessions, which field is
//! focused, the power buttons and the greeter's own notices. GPUI-free; the
//! view in `ui` owns one and renders it.

use crate::auth::{Conversation, Message, Tone};
use crate::sessions::{self, Session};
use std::time::{Duration, Instant};

/// How long an armed power button waits for its second press (bark's).
const ARM_WINDOW: Duration = Duration::from_secs(3);

/// A button that needs two presses within `ARM_WINDOW`, from bark.
#[derive(Clone, Copy, Debug, Default)]
pub struct Arm {
    armed_at: Option<Instant>,
}

impl Arm {
    /// Returns `true` when this press should fire.
    pub fn press(&mut self, now: Instant) -> bool {
        if self.is_armed(now) {
            self.armed_at = None;
            true
        } else {
            self.armed_at = Some(now);
            false
        }
    }

    pub fn is_armed(&self, now: Instant) -> bool {
        self.armed_at
            .is_some_and(|armed| now.saturating_duration_since(armed) < ARM_WINDOW)
    }

    pub fn disarm(&mut self) {
        self.armed_at = None;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Power {
    Reboot,
    Shutdown,
}

/// The rows Tab moves between.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Username,
    /// The answer to greetd's question; only there while one is asked.
    Answer,
    Session,
}

impl Field {
    /// The row after this one; the answer row is skipped when nothing is
    /// being asked.
    pub fn next(self, asking: bool) -> Self {
        match self {
            Self::Username if asking => Self::Answer,
            Self::Username | Self::Answer => Self::Session,
            Self::Session => Self::Username,
        }
    }

    pub fn previous(self, asking: bool) -> Self {
        match self {
            Self::Username => Self::Session,
            Self::Session if asking => Self::Answer,
            Self::Answer | Self::Session => Self::Username,
        }
    }
}

pub struct Greeter {
    pub conversation: Conversation,
    sessions: Vec<Session>,
    selected: usize,
    pub reboot: Arm,
    pub shutdown: Arm,
    /// lichen's own feedback (no sessions, a power command failed).
    notice: Option<Message>,
}

impl Greeter {
    /// `wanted` picks the first session by id or name; otherwise the first.
    pub fn new(sessions: Vec<Session>, wanted: Option<&str>) -> Self {
        let selected = wanted
            .and_then(|wanted| sessions::find(&sessions, wanted))
            .unwrap_or(0);
        let notice = sessions
            .is_empty()
            .then(|| Message::error("No Wayland sessions found"));
        Self {
            conversation: Conversation::new(),
            sessions,
            selected,
            reboot: Arm::default(),
            shutdown: Arm::default(),
            notice,
        }
    }

    pub fn session(&self) -> Option<&Session> {
        self.sessions.get(self.selected)
    }

    pub fn session_count(&self) -> usize {
        self.sessions.len()
    }

    /// Moves the selection by `step`, wrapping at both ends.
    pub fn cycle_session(&mut self, step: isize) {
        let Ok(count) = isize::try_from(self.sessions.len()) else {
            return;
        };
        if count == 0 {
            return;
        }
        let selected = isize::try_from(self.selected).unwrap_or(0);
        self.selected = usize::try_from((selected + step).rem_euclid(count)).unwrap_or(0);
    }

    /// Presses a power button: the first press arms it (and disarms the
    /// other), the second within the window fires.
    pub fn press_power(&mut self, power: Power, now: Instant) -> bool {
        let (pressed, other) = match power {
            Power::Reboot => (&mut self.reboot, &mut self.shutdown),
            Power::Shutdown => (&mut self.shutdown, &mut self.reboot),
        };
        other.disarm();
        pressed.press(now)
    }

    pub fn notify(&mut self, tone: Tone, text: impl Into<String>) {
        self.notice = Some(Message {
            tone,
            text: text.into(),
        });
    }

    pub fn clear_notice(&mut self) {
        // "No sessions" stays: nothing the user does fixes it.
        if !self.sessions.is_empty() {
            self.notice = None;
        }
    }

    /// What the feedback line shows: the conversation's messages, then
    /// lichen's notice, newest last.
    pub fn feedback(&self) -> Vec<&Message> {
        self.conversation
            .messages()
            .iter()
            .chain(self.notice.as_ref())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(id: &str, name: &str) -> Session {
        Session {
            id: id.to_owned(),
            name: name.to_owned(),
            exec: vec![id.to_owned()],
            desktop_names: Vec::new(),
        }
    }

    fn three() -> Vec<Session> {
        vec![
            session("cage", "Cage"),
            session("niri", "Niri"),
            session("sway", "Sway"),
        ]
    }

    #[test]
    fn first_press_only_arms() {
        let t0 = Instant::now();
        let mut arm = Arm::default();
        assert!(!arm.press(t0));
        assert!(arm.is_armed(t0));
    }

    #[test]
    fn second_press_in_time_fires() {
        let t0 = Instant::now();
        let mut arm = Arm::default();
        arm.press(t0);
        assert!(arm.press(t0 + Duration::from_secs(2)));
        assert!(!arm.is_armed(t0 + Duration::from_secs(2)));
    }

    #[test]
    fn late_second_press_arms_again() {
        let t0 = Instant::now();
        let mut arm = Arm::default();
        arm.press(t0);
        assert!(!arm.press(t0 + Duration::from_secs(4)));
        assert!(arm.is_armed(t0 + Duration::from_secs(4)));
    }

    #[test]
    fn pressing_one_power_button_disarms_the_other() {
        let t0 = Instant::now();
        let mut greeter = Greeter::new(three(), None);
        assert!(!greeter.press_power(Power::Reboot, t0));
        assert!(!greeter.press_power(Power::Shutdown, t0));
        assert!(!greeter.reboot.is_armed(t0));
        assert!(greeter.press_power(Power::Shutdown, t0));
    }

    #[test]
    fn tab_order_skips_the_answer_unless_asked() {
        assert_eq!(Field::Username.next(false), Field::Session);
        assert_eq!(Field::Username.next(true), Field::Answer);
        assert_eq!(Field::Answer.next(true), Field::Session);
        assert_eq!(Field::Session.next(true), Field::Username);
        assert_eq!(Field::Username.previous(true), Field::Session);
        assert_eq!(Field::Session.previous(false), Field::Username);
        assert_eq!(Field::Session.previous(true), Field::Answer);
        assert_eq!(Field::Answer.previous(true), Field::Username);
    }

    #[test]
    fn picks_the_wanted_session() {
        let greeter = Greeter::new(three(), Some("NIRI"));
        assert_eq!(greeter.session().map(|s| s.id.as_str()), Some("niri"));
        let greeter = Greeter::new(three(), Some("Sway"));
        assert_eq!(greeter.session().map(|s| s.id.as_str()), Some("sway"));
        let greeter = Greeter::new(three(), Some("gnome"));
        assert_eq!(greeter.session().map(|s| s.id.as_str()), Some("cage"));
    }

    #[test]
    fn cycling_wraps_both_ways() {
        let mut greeter = Greeter::new(three(), None);
        greeter.cycle_session(-1);
        assert_eq!(greeter.session().map(|s| s.id.as_str()), Some("sway"));
        greeter.cycle_session(1);
        greeter.cycle_session(1);
        assert_eq!(greeter.session().map(|s| s.id.as_str()), Some("niri"));
    }

    #[test]
    fn no_sessions_is_a_lasting_notice() {
        let mut greeter = Greeter::new(Vec::new(), Some("niri"));
        greeter.cycle_session(1);
        assert_eq!(greeter.session(), None);
        greeter.clear_notice();
        assert_eq!(
            greeter.feedback(),
            [&Message {
                tone: Tone::Error,
                text: "No Wayland sessions found".to_owned()
            }]
        );
    }

    #[test]
    fn feedback_puts_the_notice_last() {
        let mut greeter = Greeter::new(three(), None);
        assert_eq!(greeter.feedback(), [] as [&Message; 0]);
        greeter.notify(Tone::Info, "Rebooting");
        assert_eq!(greeter.feedback().len(), 1);
        greeter.clear_notice();
        assert_eq!(greeter.feedback(), [] as [&Message; 0]);
    }
}
