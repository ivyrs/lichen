use super::*;

/// `greetd_ipc`'s types have no `PartialEq`, so compare what they print.
macro_rules! same {
    ($actual:expr, $expected:expr $(,)?) => {
        assert_eq!(format!("{:?}", $actual), format!("{:?}", $expected))
    };
}

fn secret(text: &str) -> Secret {
    Secret::new(text.to_owned())
}

fn ask(kind: AuthMessageType, text: &str) -> Response {
    Response::AuthMessage {
        auth_message_type: kind,
        auth_message: text.to_owned(),
    }
}

fn error(error_type: ErrorType, description: &str) -> Response {
    Response::Error {
        error_type,
        description: description.to_owned(),
    }
}

fn create(username: &str) -> Request {
    Request::CreateSession {
        username: username.to_owned(),
    }
}

/// A conversation that has been asked for ivy's password.
fn asked() -> Conversation {
    let mut conversation = Conversation::new();
    conversation.begin("ivy");
    conversation.handle(ask(AuthMessageType::Secret, "Password:"));
    conversation
}

#[test]
fn begins_with_create_session() {
    let mut conversation = Conversation::new();
    same!(conversation.state(), &State::Idle);
    same!(conversation.begin("  ivy "), Some(create("ivy")));
    same!(conversation.state(), &State::Waiting(Pending::Create));
    assert!(conversation.is_busy());
}

#[test]
fn will_not_begin_without_a_name_or_while_busy() {
    let mut conversation = Conversation::new();
    assert!(conversation.begin("   ").is_none());
    same!(conversation.state(), &State::Idle);

    conversation.begin("ivy");
    assert!(conversation.begin("other").is_none());
}

#[test]
fn a_question_waits_for_the_user() {
    let conversation = asked();
    same!(
        conversation.question(),
        Some(&Question {
            secret: true,
            text: "Password:".to_owned()
        })
    );

    let mut conversation = Conversation::new();
    conversation.begin("ivy");
    same!(
        conversation.handle(ask(AuthMessageType::Visible, "Code:")),
        Next::Wait
    );
    same!(conversation.question().map(|q| q.secret), Some(false));
}

#[test]
fn happy_path_launches_then_exits() {
    let mut conversation = asked();
    same!(
        conversation.answer(secret("hunter2")),
        Some(Request::PostAuthMessageResponse {
            response: Some("hunter2".to_owned())
        })
    );
    same!(conversation.state(), &State::Waiting(Pending::Answer));
    same!(conversation.handle(Response::Success), Next::Launch);
    same!(conversation.state(), &State::Authenticated);

    let cmd = vec!["niri-session".to_owned()];
    let env = vec!["XDG_SESSION_TYPE=wayland".to_owned()];
    same!(
        conversation.start(cmd.clone(), env.clone()),
        Some(Request::StartSession { cmd, env })
    );
    same!(conversation.handle(Response::Success), Next::Exit);
    same!(conversation.state(), &State::Started);
    // Nothing more can happen.
    assert!(conversation.begin("ivy").is_none());
    assert!(conversation.cancel().is_none());
}

#[test]
fn passwordless_login_launches_straight_away() {
    let mut conversation = Conversation::new();
    conversation.begin("kiosk");
    same!(conversation.handle(Response::Success), Next::Launch);
}

#[test]
fn wrong_answer_cancels_and_asks_again() {
    let mut conversation = asked();
    conversation.answer(secret("wrong"));
    same!(
        conversation.handle(error(ErrorType::AuthError, "pam_authenticate: AUTH_ERR")),
        Next::Send(Request::CancelSession)
    );
    same!(
        conversation.state(),
        &State::Waiting(Pending::Cancel { retry: true })
    );
    same!(
        conversation.handle(Response::Success),
        Next::Send(create("ivy"))
    );
    same!(
        conversation.handle(ask(AuthMessageType::Secret, "Password:")),
        Next::Wait
    );
    assert!(conversation.question().is_some());
    // The failure stays on screen until the next answer.
    same!(conversation.messages(), [Message::error("Login incorrect")]);
    conversation.answer(secret("right"));
    assert_eq!(conversation.messages(), []);
}

#[test]
fn other_errors_end_the_login() {
    let mut conversation = Conversation::new();
    conversation.begin("ivy");
    same!(
        conversation.handle(error(ErrorType::Error, "unable to get user")),
        Next::Send(Request::CancelSession)
    );
    // A failure to even start never loops back into another attempt.
    same!(conversation.handle(Response::Success), Next::Wait);
    same!(conversation.state(), &State::Idle);
    same!(
        conversation.messages(),
        [Message::error("unable to get user")]
    );
}

#[test]
fn cancel_errors_still_end_the_login() {
    let mut conversation = asked();
    conversation.cancel();
    same!(
        conversation.handle(error(ErrorType::Error, "no session")),
        Next::Wait
    );
    same!(conversation.state(), &State::Idle);
}

#[test]
fn info_and_error_messages_are_kept_and_acknowledged() {
    let mut conversation = Conversation::new();
    conversation.begin("ivy");
    same!(
        conversation.handle(ask(AuthMessageType::Info, "  Welcome back. \n")),
        Next::Send(Request::PostAuthMessageResponse { response: None })
    );
    same!(conversation.state(), &State::Waiting(Pending::Acknowledge));
    same!(
        conversation.handle(ask(AuthMessageType::Error, "Caps lock is on")),
        Next::Send(Request::PostAuthMessageResponse { response: None })
    );
    conversation.handle(ask(AuthMessageType::Secret, "Password:"));
    same!(
        conversation.messages(),
        [
            Message::info("Welcome back."),
            Message::error("Caps lock is on")
        ]
    );
}

#[test]
fn empty_info_messages_are_not_shown() {
    let mut conversation = Conversation::new();
    conversation.begin("ivy");
    conversation.handle(ask(AuthMessageType::Info, " "));
    assert_eq!(conversation.messages(), []);
}

#[test]
fn cancel_while_asked_sends_cancel_session() {
    let mut conversation = asked();
    same!(conversation.cancel(), Some(Request::CancelSession));
    same!(
        conversation.state(),
        &State::Waiting(Pending::Cancel { retry: false })
    );
    same!(conversation.handle(Response::Success), Next::Wait);
    same!(conversation.state(), &State::Idle);
    assert!(conversation.cancel().is_none());
}

#[test]
fn cancel_while_busy_cancels_when_greetd_replies() {
    let mut conversation = asked();
    conversation.answer(secret("hunter2"));
    assert!(conversation.cancel().is_none());
    // Logged in after all, but the user wanted out.
    same!(
        conversation.handle(Response::Success),
        Next::Send(Request::CancelSession)
    );
    same!(conversation.handle(Response::Success), Next::Wait);
    same!(conversation.state(), &State::Idle);
}

#[test]
fn cancel_while_busy_does_not_retry_a_wrong_answer() {
    let mut conversation = asked();
    conversation.answer(secret("wrong"));
    conversation.cancel();
    conversation.handle(error(ErrorType::AuthError, "AUTH_ERR"));
    same!(conversation.handle(Response::Success), Next::Wait);
    same!(conversation.state(), &State::Idle);
}

#[test]
fn a_started_session_cannot_be_cancelled() {
    let mut conversation = asked();
    conversation.answer(secret("hunter2"));
    conversation.handle(Response::Success);
    conversation.start(vec!["sway".to_owned()], Vec::new());
    assert!(conversation.cancel().is_none());
    same!(conversation.handle(Response::Success), Next::Exit);
}

#[test]
fn a_failed_start_ends_the_login() {
    let mut conversation = asked();
    conversation.answer(secret("hunter2"));
    conversation.handle(Response::Success);
    conversation.start(vec!["sway".to_owned()], Vec::new());
    same!(
        conversation.handle(error(ErrorType::Error, "session is not ready")),
        Next::Send(Request::CancelSession)
    );
    same!(conversation.handle(Response::Success), Next::Wait);
    same!(conversation.state(), &State::Idle);
}

#[test]
fn out_of_turn_calls_do_nothing() {
    let mut conversation = Conversation::new();
    assert!(conversation.answer(secret("x")).is_none());
    assert!(conversation.start(Vec::new(), Vec::new()).is_none());
    same!(conversation.handle(Response::Success), Next::Wait);
    same!(conversation.state(), &State::Idle);

    let mut conversation = asked();
    assert!(conversation.start(Vec::new(), Vec::new()).is_none());
}

#[test]
fn begin_replaces_a_login_waiting_for_an_answer() {
    let mut conversation = asked();
    same!(conversation.begin("other"), Some(create("other")));
}

#[test]
fn a_lost_connection_resets() {
    let mut conversation = asked();
    conversation.answer(secret("x"));
    conversation.lost(&TransportError("broken pipe".to_owned()));
    same!(conversation.state(), &State::Idle);
    same!(
        conversation.messages(),
        [Message::error("Lost greetd: broken pipe")]
    );
}

#[test]
fn secrets_never_print_and_requests_are_wiped() {
    same!(format!("{:?}", secret("hunter2")), "Secret(..)");

    let mut request = Request::PostAuthMessageResponse {
        response: Some("hunter2".to_owned()),
    };
    wipe_request(&mut request);
    same!(
        request,
        Request::PostAuthMessageResponse {
            response: Some(String::new())
        }
    );
}

mod simulated {
    use super::*;
    use crate::auth::simulated::{CODE, PASSWORD};
    use std::time::Duration;

    fn backend() -> Simulated {
        Simulated::new(Duration::ZERO)
    }

    fn begin(
        conversation: &mut Conversation,
        backend: &mut Simulated,
        user: &str,
    ) -> Result<Next, TransportError> {
        let request = conversation
            .begin(user)
            .ok_or(TransportError("busy".into()))?;
        exchange(conversation, backend, request)
    }

    fn answer(
        conversation: &mut Conversation,
        backend: &mut Simulated,
        text: &str,
    ) -> Result<Next, TransportError> {
        let request = conversation
            .answer(secret(text))
            .ok_or(TransportError("nothing asked".into()))?;
        exchange(conversation, backend, request)
    }

    #[test]
    fn logs_in_and_starts_a_session() -> Result<(), TransportError> {
        let (mut conversation, mut backend) = (Conversation::new(), backend());
        same!(begin(&mut conversation, &mut backend, "ivy")?, Next::Wait);
        same!(conversation.question().map(|q| q.secret), Some(true));
        same!(
            answer(&mut conversation, &mut backend, PASSWORD)?,
            Next::Launch
        );

        let request = conversation
            .start(vec!["niri-session".into()], vec!["A=b".into()])
            .ok_or(TransportError("not logged in".into()))?;
        same!(
            exchange(&mut conversation, &mut backend, request)?,
            Next::Exit
        );
        same!(
            backend.started,
            Some((vec!["niri-session".to_owned()], vec!["A=b".to_owned()]))
        );
        Ok(())
    }

    #[test]
    fn retries_after_a_wrong_password() -> Result<(), TransportError> {
        let (mut conversation, mut backend) = (Conversation::new(), backend());
        begin(&mut conversation, &mut backend, "ivy")?;
        same!(answer(&mut conversation, &mut backend, "nope")?, Next::Wait);
        assert!(conversation.question().is_some());
        same!(conversation.messages(), [Message::error("Login incorrect")]);
        same!(
            answer(&mut conversation, &mut backend, PASSWORD)?,
            Next::Launch
        );
        Ok(())
    }

    #[test]
    fn second_factor_shows_info_and_a_visible_prompt() -> Result<(), TransportError> {
        let (mut conversation, mut backend) = (Conversation::new(), backend());
        begin(&mut conversation, &mut backend, "otp")?;
        answer(&mut conversation, &mut backend, PASSWORD)?;
        same!(
            conversation.question(),
            Some(&Question {
                secret: false,
                text: "Verification code:".to_owned()
            })
        );
        same!(
            conversation.messages(),
            [Message::info("A code was sent to your device.")]
        );
        same!(answer(&mut conversation, &mut backend, CODE)?, Next::Launch);
        Ok(())
    }

    #[test]
    fn wrong_code_fails_after_the_last_question() -> Result<(), TransportError> {
        let (mut conversation, mut backend) = (Conversation::new(), backend());
        begin(&mut conversation, &mut backend, "otp")?;
        answer(&mut conversation, &mut backend, PASSWORD)?;
        same!(
            answer(&mut conversation, &mut backend, "000000")?,
            Next::Wait
        );
        same!(conversation.question().map(|q| q.secret), Some(true));
        same!(conversation.messages(), [Message::error("Login incorrect")]);
        Ok(())
    }

    #[test]
    fn account_errors_end_the_login() -> Result<(), TransportError> {
        let (mut conversation, mut backend) = (Conversation::new(), backend());
        begin(&mut conversation, &mut backend, "expired")?;
        same!(
            answer(&mut conversation, &mut backend, PASSWORD)?,
            Next::Wait
        );
        same!(conversation.state(), &State::Idle);
        same!(
            conversation.messages(),
            [
                Message::error("Your account has expired."),
                Message::error("pam_acct_mgmt: ACCT_EXPIRED")
            ]
        );
        Ok(())
    }

    #[test]
    fn cancelling_leaves_the_backend_idle() -> Result<(), TransportError> {
        let (mut conversation, mut backend) = (Conversation::new(), backend());
        begin(&mut conversation, &mut backend, "ivy")?;
        let request = conversation
            .cancel()
            .ok_or(TransportError("nothing to cancel".into()))?;
        same!(
            exchange(&mut conversation, &mut backend, request)?,
            Next::Wait
        );
        same!(conversation.state(), &State::Idle);
        // Answering now is an error from the backend too.
        assert!(matches!(
            backend.roundtrip(&Request::PostAuthMessageResponse { response: None })?,
            Response::Error { .. }
        ));
        Ok(())
    }
}
