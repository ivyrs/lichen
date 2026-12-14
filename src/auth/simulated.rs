//! A stand-in for greetd and PAM, for the preview and the tests.
//!
//! It follows greetd's protocol: one login at a time, questions answered in
//! order, errors that end the login. Its accounts:
//!
//! - any user: `Password:`, and the password is `lichen`;
//! - `otp`: the password, then an info message and a visible
//!   `Verification code:` (`123456`), like a second factor;
//! - `expired`: the password, then a PAM error message and a failure.

use super::{AuthMessageType, ErrorType, Request, Response, Transport, TransportError};
use std::time::Duration;

pub const PASSWORD: &str = "lichen";
pub const CODE: &str = "123456";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Password,
    CodeNotice,
    Code,
    ExpiredNotice,
    Expired,
    Ready,
}

#[derive(Debug, Default)]
pub struct Simulated {
    /// The login being configured: its user and where it is.
    login: Option<(String, Step)>,
    wrong: bool,
    /// The last session started, for the tests.
    pub started: Option<(Vec<String>, Vec<String>)>,
    /// How long each response takes, so the preview shows its busy state.
    pub delay: Duration,
}

impl Simulated {
    pub fn new(delay: Duration) -> Self {
        Self {
            delay,
            ..Self::default()
        }
    }

    fn question(step: Step) -> Response {
        let (auth_message_type, text) = match step {
            Step::Password => (AuthMessageType::Secret, "Password:"),
            Step::CodeNotice => (AuthMessageType::Info, "A code was sent to your device."),
            Step::Code => (AuthMessageType::Visible, "Verification code:"),
            Step::ExpiredNotice => (AuthMessageType::Error, "Your account has expired."),
            Step::Expired | Step::Ready => return Response::Success,
        };
        Response::AuthMessage {
            auth_message_type,
            auth_message: text.to_owned(),
        }
    }

    fn error(error_type: ErrorType, description: &str) -> Response {
        Response::Error {
            error_type,
            description: description.to_owned(),
        }
    }

    fn post(&mut self, answer: Option<&str>) -> Response {
        let Some((user, step)) = self.login.take() else {
            return Self::error(ErrorType::Error, "no session under configuration");
        };
        let next = match (step, answer) {
            (Step::Password, Some(answer)) => {
                self.wrong = answer != PASSWORD;
                match user.as_str() {
                    "otp" => Step::CodeNotice,
                    "expired" => Step::ExpiredNotice,
                    _ => Step::Ready,
                }
            }
            (Step::Code, Some(answer)) => {
                self.wrong |= answer != CODE;
                Step::Ready
            }
            (Step::CodeNotice, None) => Step::Code,
            (Step::ExpiredNotice, None) => Step::Expired,
            (Step::Ready | Step::Expired, _) => {
                return Self::error(ErrorType::Error, "session has no pending questions");
            }
            _ => return Self::error(ErrorType::Error, "unexpected response"),
        };

        // Like PAM, a wrong answer only shows once every question is done.
        if next == Step::Ready && self.wrong {
            return Self::error(ErrorType::AuthError, "pam_authenticate: AUTH_ERR");
        }
        if next == Step::Expired {
            return Self::error(ErrorType::Error, "pam_acct_mgmt: ACCT_EXPIRED");
        }
        self.login = Some((user, next));
        Self::question(next)
    }
}

impl Transport for Simulated {
    fn roundtrip(&mut self, request: &Request) -> Result<Response, TransportError> {
        if !self.delay.is_zero() {
            std::thread::sleep(self.delay);
        }
        Ok(match request {
            Request::CreateSession { username } => {
                self.wrong = false;
                self.login = Some((username.clone(), Step::Password));
                Self::question(Step::Password)
            }
            Request::PostAuthMessageResponse { response } => self.post(response.as_deref()),
            Request::StartSession { cmd, env } => match self.login.take() {
                Some((_, Step::Ready)) => {
                    self.started = Some((cmd.clone(), env.clone()));
                    Response::Success
                }
                Some(login) => {
                    self.login = Some(login);
                    Self::error(ErrorType::Error, "session is not ready")
                }
                None => Self::error(ErrorType::Error, "no session active"),
            },
            Request::CancelSession => {
                self.login = None;
                Response::Success
            }
        })
    }
}
