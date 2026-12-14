//! The greetd login conversation, independent of the UI and of IO.
//!
//! [`Conversation`] is a state machine over greetd's IPC messages: the UI
//! asks it for the next [`Request`] (start, answer, cancel, launch) and feeds
//! it each [`Response`]; it says what to send next without the user, if
//! anything. A [`Transport`] carries the messages: [`Greetd`] over
//! `GREETD_SOCK`, or [`Simulated`] for the preview and the tests.
//!
//! Answers travel as [`Secret`]s, which never print and are wiped when
//! dropped. Nothing here logs a request.

mod greetd;
mod simulated;

pub use greetd::Greetd;
pub use greetd_ipc::{AuthMessageType, ErrorType, Request, Response};
pub use simulated::Simulated;

use std::fmt;

/// Moves messages to greetd and back, one request at a time.
pub trait Transport: Send {
    fn roundtrip(&mut self, request: &Request) -> Result<Response, TransportError>;
}

/// The connection to greetd failed; the conversation is lost.
#[derive(Debug)]
pub struct TransportError(pub String);

impl fmt::Display for TransportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for TransportError {}

/// Text the user typed into a prompt. It never prints, and its bytes are
/// overwritten when it is dropped.
pub struct Secret(String);

impl Secret {
    pub fn new(text: String) -> Self {
        Self(text)
    }

    /// Moves the text out, for the request that carries it to greetd.
    fn reveal(mut self) -> String {
        std::mem::take(&mut self.0)
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(..)")
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        wipe(&mut self.0);
    }
}

/// Overwrites `text`'s bytes before releasing them. Best effort: copies
/// made elsewhere (by serialisation, say) are out of reach.
pub fn wipe(text: &mut String) {
    let mut bytes = std::mem::take(text).into_bytes();
    bytes.fill(0);
    // Keeps the compiler from dropping the fill as a dead store.
    std::hint::black_box(&bytes);
}

/// Wipes the answer a request carried once it has been sent.
pub fn wipe_request(request: &mut Request) {
    if let Request::PostAuthMessageResponse {
        response: Some(answer),
    } = request
    {
        wipe(answer);
    }
}

/// What greetd asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Question {
    /// Whether the answer is hidden while typed.
    pub secret: bool,
    /// PAM's prompt, e.g. `Password: `.
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Info,
    Error,
}

/// A line of feedback for the user: PAM's info and error messages, and
/// lichen's own about failures.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub tone: Tone,
    pub text: String,
}

impl Message {
    fn info(text: impl Into<String>) -> Self {
        Self {
            tone: Tone::Info,
            text: text.into(),
        }
    }

    fn error(text: impl Into<String>) -> Self {
        Self {
            tone: Tone::Error,
            text: text.into(),
        }
    }
}

/// The request a conversation is waiting on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pending {
    Create,
    Answer,
    /// Acknowledging an info or error message.
    Acknowledge,
    Start,
    Cancel {
        /// Whether to ask for the same user again once cancelled.
        retry: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    /// No login under way.
    Idle,
    /// A request is with greetd.
    Waiting(Pending),
    /// greetd asked something only the user can answer.
    Asking(Question),
    /// Logged in: a session can be started.
    Authenticated,
    /// The session starts once the greeter exits.
    Started,
}

/// What the caller should do after a response.
#[derive(Debug)]
pub enum Next {
    /// Send this to greetd straight away.
    Send(Request),
    /// Wait for the user.
    Wait,
    /// Start a session: call [`Conversation::start`].
    Launch,
    /// The session is scheduled: exit so greetd can start it.
    Exit,
}

#[derive(Debug)]
pub struct Conversation {
    state: State,
    username: String,
    messages: Vec<Message>,
    /// The user cancelled while a request was with greetd.
    abandoned: bool,
}

impl Default for Conversation {
    fn default() -> Self {
        Self::new()
    }
}

impl Conversation {
    pub fn new() -> Self {
        Self {
            state: State::Idle,
            username: String::new(),
            messages: Vec::new(),
            abandoned: false,
        }
    }

    pub fn state(&self) -> &State {
        &self.state
    }

    /// Whom the current (or last) login is for.
    pub fn username(&self) -> &str {
        &self.username
    }

    /// Feedback since the user last started or answered, oldest first.
    pub fn messages(&self) -> &[Message] {
        &self.messages
    }

    pub fn is_busy(&self) -> bool {
        matches!(self.state, State::Waiting(_))
    }

    pub fn question(&self) -> Option<&Question> {
        match &self.state {
            State::Asking(question) => Some(question),
            _ => None,
        }
    }

    /// Starts logging in as `username`. Replaces a login that is waiting
    /// for an answer (greetd cancels that one itself). `None` while a
    /// request is in flight, or once a session has started.
    pub fn begin(&mut self, username: &str) -> Option<Request> {
        match self.state {
            State::Idle | State::Asking(_) | State::Authenticated => {}
            State::Waiting(_) | State::Started => return None,
        }
        let username = username.trim();
        if username.is_empty() {
            return None;
        }
        self.username = username.to_owned();
        self.messages.clear();
        self.abandoned = false;
        self.state = State::Waiting(Pending::Create);
        Some(Request::CreateSession {
            username: self.username.clone(),
        })
    }

    /// Answers the question greetd asked. `None` when nothing was asked.
    pub fn answer(&mut self, answer: Secret) -> Option<Request> {
        if !matches!(self.state, State::Asking(_)) {
            return None;
        }
        self.messages.clear();
        self.state = State::Waiting(Pending::Answer);
        Some(Request::PostAuthMessageResponse {
            response: Some(answer.reveal()),
        })
    }

    /// Starts the session `cmd` with `env` once logged in.
    pub fn start(&mut self, cmd: Vec<String>, env: Vec<String>) -> Option<Request> {
        if self.state != State::Authenticated {
            return None;
        }
        self.state = State::Waiting(Pending::Start);
        Some(Request::StartSession { cmd, env })
    }

    /// Gives up on the login under way. With a request in flight, the
    /// cancel is sent when its response arrives. `None` when there is
    /// nothing to send now.
    pub fn cancel(&mut self) -> Option<Request> {
        match self.state {
            State::Asking(_) | State::Authenticated => {
                self.messages.clear();
                self.state = State::Waiting(Pending::Cancel { retry: false });
                Some(Request::CancelSession)
            }
            // A started session cannot be called back.
            State::Waiting(Pending::Cancel { .. } | Pending::Start) | State::Idle | State::Started => {
                None
            }
            State::Waiting(_) => {
                self.abandoned = true;
                None
            }
        }
    }

    /// The connection broke: whatever was under way is gone.
    pub fn lost(&mut self, error: &TransportError) {
        self.state = State::Idle;
        self.abandoned = false;
        self.messages
            .push(Message::error(format!("Lost greetd: {error}")));
    }

    /// Takes greetd's response to the request in flight.
    pub fn handle(&mut self, response: Response) -> Next {
        let State::Waiting(pending) = self.state else {
            // Nothing was asked; nothing to do.
            return Next::Wait;
        };

        if let Pending::Cancel { retry } = pending {
            // Whatever greetd says, there is no login any more.
            self.state = State::Idle;
            self.abandoned = false;
            return if retry {
                let username = self.username.clone();
                self.state = State::Waiting(Pending::Create);
                Next::Send(Request::CreateSession { username })
            } else {
                Next::Wait
            };
        }

        if self.abandoned && !matches!(response, Response::Error { .. }) {
            self.abandoned = false;
            self.state = State::Waiting(Pending::Cancel { retry: false });
            return Next::Send(Request::CancelSession);
        }

        match response {
            Response::AuthMessage {
                auth_message_type,
                auth_message,
            } => match auth_message_type {
                AuthMessageType::Visible | AuthMessageType::Secret => {
                    self.state = State::Asking(Question {
                        secret: matches!(auth_message_type, AuthMessageType::Secret),
                        text: auth_message,
                    });
                    Next::Wait
                }
                // Shown, then acknowledged so PAM carries on.
                AuthMessageType::Info | AuthMessageType::Error => {
                    let text = auth_message.trim().to_owned();
                    if !text.is_empty() {
                        self.messages.push(if matches!(auth_message_type, AuthMessageType::Info) {
                            Message::info(text)
                        } else {
                            Message::error(text)
                        });
                    }
                    self.state = State::Waiting(Pending::Acknowledge);
                    Next::Send(Request::PostAuthMessageResponse { response: None })
                }
            },
            Response::Success if pending == Pending::Start => {
                self.state = State::Started;
                Next::Exit
            }
            Response::Success => {
                self.state = State::Authenticated;
                Next::Launch
            }
            Response::Error {
                error_type,
                description,
            } => {
                let auth = matches!(error_type, ErrorType::AuthError);
                self.messages.push(Message::error(if auth {
                    "Login incorrect".to_owned()
                } else {
                    description
                }));
                // greetd drops a failed login itself, but a cancel makes
                // sure nothing half-configured is left behind. A wrong
                // answer asks again; anything else waits for the user.
                let retry = auth && pending == Pending::Answer && !self.abandoned;
                self.abandoned = false;
                self.state = State::Waiting(Pending::Cancel { retry });
                Next::Send(Request::CancelSession)
            }
        }
    }
}

/// Sends `request` and keeps going until the user is needed: the whole
/// exchange a UI drives one step at a time. Used by the tests.
#[cfg(test)]
pub fn exchange(
    conversation: &mut Conversation,
    transport: &mut dyn Transport,
    request: Request,
) -> Result<Next, TransportError> {
    let mut request = request;
    loop {
        let response = transport.roundtrip(&request);
        wipe_request(&mut request);
        match conversation.handle(response?) {
            Next::Send(next) => request = next,
            next => return Ok(next),
        }
    }
}

#[cfg(test)]
mod tests;
