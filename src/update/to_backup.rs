//! `orcargo restore`: puts the data of a stack back to one of its backups. The version stays the same, and what
//! the stack holds now is backed up first.

use super::{
    back_up_first, back_up_question, backup, utc, Change, Event, Machine, Person, Stack,
    UpdateError, NO_COMMAND,
};
use crate::restore_points::{self, BackupName, PointsError, RestorePoint};
use crate::version::Version;

/// What a person asks for.
#[derive(Debug, Clone, Copy)]
pub struct Wish<'a> {
    /// Which backup.
    pub backup: &'a BackupName,
    /// When it was made, as the person saw it; nothing when they named only the backup.
    pub made: Option<u64>,
    /// The name of the stack, when the person typed it already. Without it they are asked.
    pub typed: Option<&'a str>,
    /// The person accepts that no backup is made first.
    pub without_backup: bool,
}

impl From<PointsError> for UpdateError {
    fn from(error: PointsError) -> Self {
        match error {
            PointsError::History(error) => Self::History(error),
            error => Self::NotRestored(error.to_string()),
        }
    }
}

/// The backup that is asked for, as it is there now, with the version that it belongs to.
fn find(
    stack: &Stack,
    machine: &dyn Machine,
    wish: &Wish<'_>,
) -> Result<(RestorePoint, Version), UpdateError> {
    let refused = |why: String| Err(UpdateError::NotRestored(why));
    let list = restore_points::list(stack, machine)?;
    if let Some(why) = list.blocked {
        return refused(why);
    }
    let name = wish.backup.as_str();
    let Some(point) = list.backups.into_iter().find(|one| &*one.name == name) else {
        return refused(format!(
            "there is no backup with the name {name}; `orcargo backups` lists them"
        ));
    };
    if wish.made.is_some_and(|made| made != point.time) {
        return refused(format!(
            "the backup {name} is another one now, from {}; look at the list again",
            utc(point.time)
        ));
    }
    match (&point.refused, &point.version) {
        (None, Some(version)) => {
            let version = version.clone();
            Ok((point, version))
        }
        (Some(why), _) => refused(format!("{name} cannot be put back: {why}")),
        (None, None) => refused(format!(
            "{name} cannot be put back: its version is not known"
        )),
    }
}

/// Puts the data back to a backup of the version in use.
///
/// # Errors
/// Why nothing was changed, or what failed.
pub fn restore_to(
    stack: &Stack,
    machine: &dyn Machine,
    person: &mut dyn Person,
    wish: &Wish<'_>,
) -> Result<(), UpdateError> {
    let mut change = Change::new(stack, machine, person)?;
    if wish.typed.is_some_and(|typed| typed != stack.name) {
        return Err(UpdateError::NotRestored(
            "the name that was typed is not the name of this stack".to_owned(),
        ));
    }
    let (point, version) = find(stack, machine, wish)?;
    let steps = restore_points::steps(stack).unwrap_or_default();
    let moment = utc(point.time);
    if !wish.without_backup && backup::command(stack).is_none() {
        return Err(UpdateError::NoBackup(NO_COMMAND.to_owned()));
    }
    change.person.show(&format!(
        "\n{}, {}: the data goes back to {moment}, from the backup {}. Version {version} stays.",
        stack.name, stack.environment, point.name
    ));
    let question = back_up_question(&moment, wish.without_backup);
    if wish.typed.is_none() && !change.person.types(&question, &stack.name) {
        return Err(UpdateError::Refused);
    }
    let kept = if wish.without_backup {
        None
    } else {
        Some(back_up_first(&mut change)?)
    };
    // The backup command can write over the very file that is asked for, or remove it.
    let (still, _) = find(stack, machine, wish)?;
    if still != point {
        return Err(UpdateError::NotRestored(format!(
            "the backup {} changed while the data of now was backed up. \
             `backup.command` must give each backup a name of its own",
            point.name
        )));
    }

    change.backup = Some(wish.backup);
    change.begin(&Event::RestoreStarted {
        time: machine.now(),
        backup: wish.backup.clone(),
        made: point.time,
        version: version.clone(),
        kept,
        by: change.person.asker(),
    })?;
    let result = change
        .steps(&steps, &version)
        .and_then(|()| change.start(&version));
    let finished = |succeeded, proven, message: &str| Event::RestoreFinished {
        time: machine.now(),
        succeeded,
        proven,
        message: message.to_owned(),
    };
    match result {
        Ok(proven) => {
            change.write(&finished(true, Some(proven), ""))?;
            change.person.show(&format!(
                "\nThe data is back to {moment}, and {version} runs."
            ));
            Ok(())
        }
        Err(reason) => {
            change.write(&finished(false, None, &reason))?;
            let way_back = kept.map_or_else(
                || "No backup of the data from before was made.".to_owned(),
                |kept| format!("The data from before is in the backup of {}.", utc(kept)),
            );
            Err(UpdateError::Failed(format!(
                "{reason}\n\nThe restore did not finish, so the data may be only partly there. Fix the cause and run \
                 the restore again, or take another backup from `orcargo backups`. {way_back}"
            )))
        }
    }
}
