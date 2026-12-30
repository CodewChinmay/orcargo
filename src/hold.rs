//! `orcargo hold`: no release may change the stack until somebody ends it. It is an event in the history, so
//! who held releases, when and why stays there. It changes nothing in the stack and does not wait for a
//! change that works now: that one goes on, and the next one is refused.

use thiserror::Error;

use crate::asker::Asker;
use crate::config::Stack;
use crate::history::{self, Event, History, HistoryError};
use crate::lock::{self, LockError};
use crate::machine::Machine;
use crate::rules::{refusals, Reason, Verdict};
use crate::version::Version;

/// Why releases could not be held or let go.
#[derive(Debug, Error)]
pub enum HoldError {
    /// The history cannot be used.
    #[error(transparent)]
    History(#[from] HistoryError),
    /// The folder for it cannot be made.
    #[error(transparent)]
    Folder(#[from] LockError),
}

/// Whether releases are held, and what speaks against `version`.
///
/// # Errors
/// When the history cannot be read.
pub fn look(
    stack: &Stack,
    machine: &dyn Machine,
    version: Option<&Version>,
) -> Result<Verdict, HistoryError> {
    let history = History::read(stack, machine)?;
    let hold = history.hold();
    let own = stack.settings.release.as_ref();
    Ok(Verdict {
        format: Verdict::FORMAT,
        hold: hold.cloned(),
        refusals: version
            .map(|version| refusals(version, Some(&history), None, own))
            .unwrap_or_default(),
    })
}

/// Holds releases from now on. A hold in force ends, so the new reason counts.
///
/// # Errors
/// When the history cannot be written.
pub fn start(
    stack: &Stack,
    machine: &dyn Machine,
    by: Option<Asker>,
    reason: Reason,
) -> Result<(), HoldError> {
    lock::make_folder(stack)?;
    let time = machine.now();
    let event = Event::HoldStarted { time, by, reason };
    Ok(history::write(stack, machine, &event)?)
}

/// Ends the hold. Without one nothing is written.
///
/// # Errors
/// When the history cannot be used.
pub fn end(stack: &Stack, machine: &dyn Machine, by: Option<Asker>) -> Result<(), HoldError> {
    if History::read(stack, machine)?.hold().is_none() {
        return Ok(());
    }
    let time = machine.now();
    Ok(history::write(
        stack,
        machine,
        &Event::HoldEnded { time, by },
    )?)
}
