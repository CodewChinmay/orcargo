//! What an app from code says about itself, from the page: where it keeps its data, what runs before a start, and which
//! page says that it works.

use axum::http::StatusCode;
use serde::{Deserialize, Serialize};

use super::api::{bad, nothing, read, session, text, Request};
use super::Accounts;
use crate::code_app::{Entries, EntryError};
use crate::machine::Machine;
use crate::panel::{refuse, Panel, Refusal};
use crate::store::{AccessError, Number};
use crate::update::{self, UpdateError};

type Answer = Result<String, Refusal>;

/// The answers as the page sends and reads them; `null` is none. They are checked apart from the shape of the request,
/// so that the page can say which one cannot be used.
#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Answers {
    data: Option<String>,
    before: Option<String>,
    health: Option<String>,
}

impl TryFrom<Answers> for Entries {
    type Error = EntryError;

    fn try_from(answers: Answers) -> Result<Self, EntryError> {
        Ok(Self {
            data: answers.data.map(TryInto::try_into).transpose()?,
            before: answers.before.map(TryInto::try_into).transpose()?,
            health: answers.health.map(TryInto::try_into).transpose()?,
        })
    }
}

impl From<Entries> for Answers {
    fn from(entries: Entries) -> Self {
        Self {
            data: entries.data.map(Into::into),
            before: entries.before.map(Into::into),
            health: entries.health.map(Into::into),
        }
    }
}

/// What a new app says about itself; nothing when the request does not say it.
pub(super) fn given(answers: Option<Answers>) -> Result<Entries, Refusal> {
    answers
        .unwrap_or_default()
        .try_into()
        .map_err(|error: EntryError| bad(&error))
}

fn unread(error: &UpdateError) -> Refusal {
    let status = match error {
        UpdateError::Entries(_) => StatusCode::CONFLICT,
        _ => StatusCode::SERVICE_UNAVAILABLE,
    };
    refuse(status, error.to_string())
}

impl Accounts {
    /// What an app says about itself now.
    pub(super) fn entries(&self, request: &Request<'_>, number: Number) -> Answer {
        nothing(request.body)?;
        let stack = self.app_of_code(number)?;
        let now =
            update::entries(&stack, self.messenger.as_ref()).map_err(|error| unread(&error))?;
        text(&Answers::from(now))
    }

    /// Begins to change that. It can move the data of the app, so it is a change as any other.
    pub(super) fn set_entries<M: Machine + Sync>(
        &self,
        panel: &Panel<M>,
        request: &Request<'_>,
        number: Number,
    ) -> Answer {
        let by = session(request.caller)?;
        // Before the body is read: who may not, or has to give the password, learns nothing.
        let actor = self.change(|change, now| {
            let actor = change.may_edit_app(by, now)?;
            if !change.managed_app(number)? {
                return Err(AccessError::NotFound);
            }
            Ok(actor)
        })?;
        let entries = given(Some(read(request.body)?))?;
        let stack = self.app_of_code(number)?;
        let machine = self.messenger.as_ref();
        // Said before anything is written down. The change decides it again under the lock.
        let now = update::entries(&stack, machine).map_err(|error| unread(&error))?;
        if now.data.is_some() && entries.data.is_none() {
            return Err(bad(&update::KEEPS_ITS_FOLDER));
        }
        let id = panel.set_entries(&stack, machine, &actor, entries)?;
        text(&serde_json::json!({ "id": id }))
    }
}
