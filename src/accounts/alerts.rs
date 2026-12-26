//! The addresses about whom the panel tells of problems in the apps it made. `docs/api.md` shows
//! each one. No answer, refusal or log line here holds the token or the chat.

use axum::http::StatusCode;
use serde::{Deserialize, Serialize};

use super::api::{bad, nothing, read, session, text, Done, Request};
use super::Accounts;
use crate::alerts::{self, Destination};
use crate::http::Endpoint;
use crate::panel::{refuse, unknown, Refusal};
use crate::people::Moment;
use crate::telegram::Chat;

type Answer = Result<String, Refusal>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Set {
    token: String,
    chat: String,
}

/// Whether somebody is told. `readable` is false when what is kept does not open with the key of
/// this panel: nobody is told then either.
#[derive(Serialize)]
#[serde(untagged)]
enum State {
    Unset {
        set: bool,
    },
    Set {
        set: bool,
        kind: &'static str,
        since: Moment,
        readable: bool,
    },
}

#[derive(Serialize)]
#[serde(untagged)]
enum Tested {
    Sent {
        sent: bool,
    },
    NotSent {
        sent: bool,
        reason: &'static str,
        advice: &'static str,
    },
}

fn not_sent((reason, advice): (&'static str, &'static str)) -> Tested {
    Tested::NotSent {
        sent: false,
        reason,
        advice,
    }
}

/// The database cannot be used. Its text names files, so it goes to the log and not to the page.
fn unusable(error: &impl std::fmt::Display) -> Refusal {
    eprintln!("orcargo: {error}");
    refuse(
        StatusCode::INTERNAL_SERVER_ERROR,
        "something is wrong on this machine; the log of the panel says what",
    )
}

impl Accounts {
    /// The chat that is told of problems in the apps of the panel; nothing when none is set.
    ///
    /// # Errors
    /// A sentence without anything secret, when the database cannot be read or what is kept does
    /// not open.
    pub(crate) fn alert_chat(&self) -> Result<Option<Chat>, String> {
        let kept = self
            .with(|store| store.alert_destination())
            .map_err(|error| error.to_string())?;
        let Some(kept) = kept else {
            return Ok(None);
        };
        Destination::open(&self.vault, &kept.sealed)
            .and_then(Destination::chat)
            .map(Some)
            .ok_or_else(|| alerts::UNREADABLE.1.to_owned())
    }

    /// Answers the addresses about the destination of the alerts.
    pub(super) fn alerts(&self, request: &Request<'_>) -> Answer {
        match request.endpoint {
            Endpoint::Alerts => self.alert_state(),
            Endpoint::SetAlerts => self.set_alerts(request),
            Endpoint::RemoveAlerts => {
                let by = session(request.caller)?;
                nothing(request.body)?;
                self.change(|change, now| change.remove_alert_destination(by, now))?;
                text(&Done {})
            }
            Endpoint::TestAlerts => self.test_alerts(request),
            _ => Err(unknown()),
        }
    }

    fn alert_state(&self) -> Answer {
        let kept = self
            .with(|store| store.alert_destination())
            .map_err(|error| unusable(&error))?;
        text(&match kept {
            None => State::Unset { set: false },
            Some(kept) => State::Set {
                set: true,
                kind: "telegram",
                since: kept.since,
                readable: Destination::open(&self.vault, &kept.sealed).is_some(),
            },
        })
    }

    fn set_alerts(&self, request: &Request<'_>) -> Answer {
        let by = session(request.caller)?;
        // Before what was sent is looked at: who may not, or has to give the password, learns nothing.
        self.change(|change, now| change.may_set_alerts(by, now).map(drop))?;
        let Set { token, chat } = read(request.body)?;
        let destination = Destination::parse(&token, &chat).map_err(|why| bad(&why))?;
        let sealed = destination
            .seal(&self.vault)
            .map_err(|error| unusable(&error))?;
        // Asked again where it is kept: the role or the session can have gone meanwhile.
        self.change(|change, now| change.set_alert_destination(by, &sealed, now))?;
        text(&Done {})
    }

    fn test_alerts(&self, request: &Request<'_>) -> Answer {
        let by = session(request.caller)?;
        nothing(request.body)?;
        let kept = self.change(|change, now| change.begin_alert_test(by, now))?;
        let Some(kept) = kept else {
            return text(&not_sent(alerts::advice(crate::telegram::Why::NoChat)));
        };
        let chat = Destination::open(&self.vault, &kept.sealed).and_then(Destination::chat);
        let Some(chat) = chat else {
            return text(&not_sent(alerts::UNREADABLE));
        };
        text(&match chat.send(self.messenger.as_ref(), alerts::TEST) {
            Ok(()) => Tested::Sent { sent: true },
            Err(error) => {
                // The chat took the token out of this text. The page gets none of it.
                eprintln!("orcargo: the test message of the alerts was not sent: {error}");
                not_sent(alerts::advice(error.why()))
            }
        })
    }
}
