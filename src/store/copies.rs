//! Who may say where the copies of the panel go. The storage itself is a private file that Docker reads
//! ([`crate::panel_copies`]); here is only the right to change it, and the activity.

use super::{AccessError, Change, What};
use crate::asker::{Asker, Role};
use crate::people::{Moment, SessionId};

/// What the activity says such a change was about. Never the address or a key.
const ABOUT: &str = "s3";

impl Change<'_> {
    /// Whether the one of this session may set or remove the storage now: an owner who gave their password a
    /// short while ago. The accounts and the key of the panel go there.
    pub(crate) fn may_set_storage(&self, by: SessionId, now: Moment) -> Result<Asker, AccessError> {
        Ok(self.important(by, Role::Owner, now)?.asker())
    }

    /// Writes down that they set or removed it.
    pub(crate) fn note_storage(
        &self,
        by: SessionId,
        now: Moment,
        what: What,
    ) -> Result<(), AccessError> {
        let asker = self.may_set_storage(by, now)?;
        Ok(self.record(now, Some(&asker), what, ABOUT)?)
    }

    /// Writes down that an owner asks for a copy now.
    pub(crate) fn note_copy(&self, by: SessionId, now: Moment) -> Result<Asker, AccessError> {
        let asker = self.asker(by, now)?;
        if asker.role < Role::Owner {
            return Err(AccessError::NotAllowed);
        }
        let asker = asker.asker();
        self.record(now, Some(&asker), What::CopySent, ABOUT)?;
        Ok(asker)
    }
}
