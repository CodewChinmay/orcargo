//! Whom the panel tells of problems in the apps it made. One row at most; the bot and the chat are
//! in it sealed, so nothing here can show them.

use rusqlite::{params, Row};

use super::{AccessError, Change, Store, StoreError, What};
use crate::asker::{Asker, Role};
use crate::people::{Moment, SessionId};

/// How many seconds lie between two test messages at least.
pub(crate) const TEST_EVERY: u64 = 30;
/// What the activity says such a change was about. Never the bot or the chat.
const ABOUT: &str = "telegram";

/// The destination as it is kept.
#[derive(Debug)]
pub(crate) struct Destination {
    /// The bot and the chat, sealed.
    pub(crate) sealed: Vec<u8>,
    /// Since when it is this one.
    pub(crate) since: Moment,
}

const KEPT: &str = "SELECT sealed, since, tested FROM alert_destination";

fn kept(row: &Row<'_>) -> rusqlite::Result<(Destination, Option<Moment>)> {
    let destination = Destination {
        sealed: row.get(0)?,
        since: row.get(1)?,
    };
    Ok((destination, row.get(2)?))
}

impl Store {
    /// The destination, when one is set.
    pub(crate) fn alert_destination(&self) -> Result<Option<Destination>, StoreError> {
        let found = self.read_one(KEPT, [], kept)?;
        Ok(found.map(|(destination, _)| destination))
    }
}

impl Change<'_> {
    /// Whether the one of this session may set or remove the destination now: an owner who gave
    /// their password a short while ago. It decides where the names of apps and their troubles go.
    pub(crate) fn may_set_alerts(&self, by: SessionId, now: Moment) -> Result<Asker, AccessError> {
        Ok(self.important(by, Role::Owner, now)?.asker())
    }

    /// Sets the destination, in place of the one before.
    pub(crate) fn set_alert_destination(
        &self,
        by: SessionId,
        sealed: &[u8],
        now: Moment,
    ) -> Result<(), AccessError> {
        let asker = self.may_set_alerts(by, now)?;
        // When a test was last asked for stays: setting it again is no way around the wait.
        self.run(
            "INSERT INTO alert_destination (one, sealed, since) VALUES (1, ?1, ?2)
             ON CONFLICT (one) DO UPDATE SET sealed = excluded.sealed, since = excluded.since",
            params![sealed, now],
        )?;
        Ok(self.record(now, Some(&asker), What::AlertsSet, ABOUT)?)
    }

    /// Takes the destination away. Whether there was one.
    pub(crate) fn remove_alert_destination(
        &self,
        by: SessionId,
        now: Moment,
    ) -> Result<bool, AccessError> {
        let asker = self.may_set_alerts(by, now)?;
        let removed = self.run("DELETE FROM alert_destination", [])? > 0;
        if removed {
            self.record(now, Some(&asker), What::AlertsRemoved, ABOUT)?;
        }
        Ok(removed)
    }

    /// Writes down that an owner asks for a test message now, and gives the destination to send it
    /// to; nothing when none is set.
    ///
    /// # Errors
    /// `Wait` when the last one was asked for less than [`TEST_EVERY`] seconds ago.
    pub(crate) fn begin_alert_test(
        &self,
        by: SessionId,
        now: Moment,
    ) -> Result<Option<Destination>, AccessError> {
        let asker = self.asker(by, now)?;
        if asker.role < Role::Owner {
            return Err(AccessError::NotAllowed);
        }
        let Some((destination, tested)) = self.one(KEPT, [], kept)? else {
            return Ok(None);
        };
        // A moment "later than now" is of a clock that went back, and holds nothing up.
        if let Some(tested) = tested.filter(|tested| *tested <= now) {
            let waited = now.since(tested);
            if waited < TEST_EVERY {
                return Err(AccessError::Wait(TEST_EVERY.saturating_sub(waited)));
            }
        }
        self.run("UPDATE alert_destination SET tested = ?1", [now])?;
        self.record(now, Some(&asker.asker()), What::AlertsTested, ABOUT)?;
        Ok(Some(destination))
    }
}
