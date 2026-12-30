//! A backup made on demand, with the same lock as a version change.

use std::time::Duration;

use thiserror::Error;

use crate::asker::Asker;
use crate::config::{BackupConfig, Stack};
use crate::history::{self, Event, HistoryError};
use crate::lock::{self, LockError};
use crate::machine::Machine;
use crate::retention::{self, New};
use crate::settings::Settings;
use crate::{catalogue, probe, status, version};

/// Why a backup could not run or be verified.
#[derive(Debug, Error)]
pub enum BackupError {
    /// The environment has no backup command.
    #[error("set `backup.command` for this environment to make a backup")]
    NoCommand,
    /// Another change holds the stack, or the lock cannot be used.
    #[error(transparent)]
    Lock(#[from] LockError),
    /// Its start or finish could not be written.
    #[error(transparent)]
    History(#[from] HistoryError),
    /// The environment could not be read.
    #[error("{0}")]
    Settings(String),
    /// The command gave no successful result.
    #[error("the backup command failed")]
    Failed,
    /// The command finished but a new backup could not be found.
    #[error("the backup command finished but a new backup time could not be verified")]
    Unverified,
}

/// The command that makes a backup now, when the environment has one.
pub(crate) fn command(stack: &Stack) -> Option<&str> {
    let command = stack.settings.backup.as_ref()?.command.as_deref()?;
    (!command.trim().is_empty()).then_some(command)
}

/// Whether a backup is known to stop the app while it runs. Only the command that Orcargo itself
/// writes for a catalogue app is known; what somebody else wrote is not guessed at.
pub(crate) fn stops_app(stack: &Stack) -> bool {
    command(stack) == Some(catalogue::BACKUP)
}

/// A backup that was made and verified.
#[derive(Debug)]
pub struct Made {
    /// The reported time of the new backup.
    pub time: u64,
    /// What to tell about older archives that were removed, or could not be. Empty when the
    /// owner chose no number to keep, and for a backup command that Orcargo did not write.
    pub tidied: Vec<String>,
}

/// Makes and verifies a backup under the stack's change lock. Records its start before running
/// the configured command. Then removes older archives where an owner chose that.
///
/// # Errors
/// When the backup could not start or its result could not be verified.
pub fn run(stack: &Stack, machine: &dyn Machine, by: Option<Asker>) -> Result<Made, BackupError> {
    let _lock = lock::change(stack)?;
    then_tidy(stack, machine, by)
}

/// A backup by itself, and only after it was made and verified, the removal of older archives
/// that the owner chose. A removal that fails is told and leaves the backup a good one. The
/// caller holds the change lock.
pub(crate) fn then_tidy(
    stack: &Stack,
    machine: &dyn Machine,
    by: Option<Asker>,
) -> Result<Made, BackupError> {
    let since = machine.now();
    let time = under_lock(stack, machine, by, false)?;
    let tidied = retention::after(stack, machine, New::Alone { since }).lines();
    Ok(Made { time, tidied })
}

/// Waits until the second of the newest backup is over. A backup has its time in seconds, and often its name
/// too: a command that finds a file of this second can leave it as it is, and the old backup would then be taken
/// for the new one.
fn leave_the_second_of_the_last(backup: &BackupConfig, machine: &dyn Machine, settings: &Settings) {
    // Without a backup before this one there is nothing to mix up.
    let Ok(last) = status::backup_time(backup, machine, settings) else {
        return;
    };
    // Once is enough for a real clock; twice, as a pretend one can stand still.
    for _ in 0..2 {
        if machine.now() != last {
            return;
        }
        machine.wait(Duration::from_secs(1));
    }
}

pub(crate) fn under_lock(
    stack: &Stack,
    machine: &dyn Machine,
    by: Option<Asker>,
    final_backup: bool,
) -> Result<u64, BackupError> {
    let command = command(stack).ok_or(BackupError::NoCommand)?;
    let backup = stack
        .settings
        .backup
        .as_ref()
        .ok_or(BackupError::NoCommand)?;
    let settings = probe::settings(stack, machine).map_err(BackupError::Settings)?;
    leave_the_second_of_the_last(backup, machine, &settings);
    let started = machine.now();
    // Without a version the backup is as good, and only `restore` cannot be sure of it.
    let version = stack
        .settings
        .version_setting
        .as_ref()
        .and_then(|setting| version::current(&settings, setting).ok());
    let begun = Event::BackupStarted {
        time: started,
        by,
        version,
    };
    history::write(stack, machine, &begun)?;
    // A backup script can write the data itself, so its output never enters the history.
    let flags = [("ORCARGO_FINAL_BACKUP", if final_backup { "1" } else { "0" })];
    let result = match machine.step(command, &flags, &mut |_| {}) {
        Ok(true) => status::backup_time(backup, machine, &settings)
            .map_err(|_| BackupError::Unverified)
            .and_then(|made| {
                (started..=machine.now())
                    .contains(&made)
                    .then_some(made)
                    .ok_or(BackupError::Unverified)
            }),
        Ok(false) | Err(_) => Err(BackupError::Failed),
    };
    history::write(
        stack,
        machine,
        &Event::BackupFinished {
            time: machine.now(),
            succeeded: result.is_ok(),
        },
    )?;
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalogue::Recipe;
    use crate::config;

    fn stack(name: &str, environment: &str) -> Stack {
        let folder =
            std::env::temp_dir().join(format!("orcargo-backup-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join(config::FILE_NAME);
        let text = format!(
            "version: 1\nname: shop\nenvironments:\n  dev:\n    compose_file: compose.yaml\n    env_file: .env\n{environment}"
        );
        std::fs::write(&path, text).unwrap();
        let stack = config::load(&path, None).unwrap();
        std::fs::remove_dir_all(&folder).unwrap();
        stack
    }

    #[test]
    fn only_the_command_orcargo_wrote_is_known_to_stop_the_app() {
        let catalogue = stack("catalogue", &Recipe::Valkey.generate().unwrap().settings);
        assert!(command(&catalogue).is_some());
        assert!(stops_app(&catalogue));

        let own =
            "    backup: {max_age: 1d, last_backup_command: ./last.sh, command: ./backup.sh}\n";
        let own = stack("own", own);
        assert_eq!(command(&own), Some("./backup.sh"));
        assert!(!stops_app(&own));

        for none in [
            "",
            "    backup: {max_age: 1d, last_backup_command: ./last.sh}\n",
            "    backup: {max_age: 1d, last_backup_command: ./last.sh, command: ' '}\n",
        ] {
            let none = stack("none", none);
            assert_eq!(command(&none), None);
            assert!(!stops_app(&none));
        }
    }
}
