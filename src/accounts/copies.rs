//! The addresses about the storage where `serve` sends the backup of the panel and those of its apps.
//! `docs/api.md` shows each one. No answer, refusal or log line here holds a key or the passphrase.

use axum::http::StatusCode;
use serde::Serialize;

use super::api::{bad, nothing, read, session, text, Done, Request};
use super::Accounts;
use crate::copies::CopyError;
use crate::http::Endpoint;
use crate::panel::{refuse, unknown, Refusal};
use crate::panel_copies::{self, Error, Given};
use crate::people::Moment;
use crate::store::What;

type Answer = Result<String, Refusal>;

#[derive(Serialize)]
#[serde(untagged)]
enum State {
    Unset {
        set: bool,
    },
    Set {
        set: bool,
        sent: Option<Moment>,
        sending: bool,
        problem: Option<String>,
    },
}

#[derive(Serialize)]
struct Kept {
    new: bool,
}

#[derive(Serialize)]
struct Copied {
    bytes: u64,
}

/// Why there is no copy, for the owner who asked. What the storage says has no key in it.
fn refusal(error: &CopyError) -> Refusal {
    let own = |status, text: &str| refuse(status, text.to_owned());
    match error {
        CopyError::Lock(crate::lock::LockError::Busy(_)) => own(
            StatusCode::CONFLICT,
            "a copy is being sent now; try again in a minute",
        ),
        CopyError::PanelNotSet => own(StatusCode::CONFLICT, "no storage is set"),
        CopyError::Passphrase => own(
            StatusCode::BAD_REQUEST,
            "there are copies in this folder already, and this passphrase does not open them: give the one they \
             were made with, or another folder",
        ),
        CopyError::Refused(_) | CopyError::Broken(_) | CopyError::NoRepository => {
            refuse(StatusCode::BAD_REQUEST, error.to_string())
        }
        // Names files of this machine.
        _ => {
            eprintln!("orcargo: {error}");
            own(
                StatusCode::INTERNAL_SERVER_ERROR,
                "something is wrong on this machine; the log of the panel says what",
            )
        }
    }
}

impl Accounts {
    /// Answers the addresses about the storage.
    pub(super) fn copies(&self, request: &Request<'_>) -> Answer {
        let own = &panel_copies::own(&self.data);
        let machine = self.messenger.as_ref();
        match request.endpoint {
            Endpoint::Copies => text(&match panel_copies::standing(own, machine) {
                None => State::Unset { set: false },
                Some(now) => State::Set {
                    set: true,
                    sent: now.sent.map(Moment),
                    sending: now.sending,
                    problem: now.problem,
                },
            }),
            Endpoint::SetCopies => {
                let by = session(request.caller)?;
                // Before what was sent is looked at: who may not, or has to give the password, learns nothing.
                self.change(|change, now| change.may_set_storage(by, now).map(drop))?;
                let given: Given = read(request.body)?;
                let file = given.file().map_err(|why| bad(&why))?;
                let tried =
                    panel_copies::try_out(own, machine, &file).map_err(|error| refusal(&error))?;
                // Asked again: the role or the session can have gone meanwhile. Written down first, so that no
                // change of the storage is missing in the activity.
                self.change(|change, now| change.note_storage(by, now, What::CopiesSet))?;
                let new = tried.keep(own, machine).map_err(|error| refusal(&error))?;
                text(&Kept { new })
            }
            Endpoint::RemoveCopies => {
                let by = session(request.caller)?;
                nothing(request.body)?;
                self.change(|change, now| change.may_set_storage(by, now).map(drop))?;
                if panel_copies::set(own, machine) {
                    self.change(|change, now| change.note_storage(by, now, What::CopiesRemoved))?;
                    panel_copies::stop(own, machine).map_err(|error| refusal(&error))?;
                }
                text(&Done {})
            }
            Endpoint::SendCopy => {
                let by = session(request.caller)?;
                nothing(request.body)?;
                if !panel_copies::set(own, machine) {
                    return Err(refusal(&CopyError::PanelNotSet));
                }
                let asker = self.change(|change, now| change.note_copy(by, now))?;
                match panel_copies::send(own, machine, Some(asker)) {
                    Ok(sent) => text(&Copied { bytes: sent.bytes }),
                    Err(Error::Copy(error)) => Err(refusal(&error)),
                    Err(error) => {
                        eprintln!("orcargo: {error}");
                        Err(refuse(
                            StatusCode::INTERNAL_SERVER_ERROR,
                            "the panel could not be backed up; the log of the panel says why",
                        ))
                    }
                }
            }
            _ => Err(unknown()),
        }
    }
}
