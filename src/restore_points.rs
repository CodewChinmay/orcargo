//! The backups that data can be put back from, each with the version it was made with. This only reads; the
//! change itself is in [`crate::update`].
//!
//! Orcargo cannot know whether the data of one version fits another one. So a backup can only be put back
//! while the version runs that it was made with, and one whose version is not certain cannot be put back.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::backup;
use crate::catalogue;
use crate::config::Stack;
use crate::history::{Ending, History, HistoryError, Kind};
use crate::machine::Machine;
use crate::probe::{self, message_of};
use crate::report::{table, Outcome};
use crate::retention;
use crate::settings::Settings;
use crate::text::ProgramText;
use crate::time::utc;
use crate::units::Bytes;
use crate::version::{self, Version};

/// The longest name of a backup.
const LONGEST: usize = 200;

/// The name of one backup, as the stack itself lists it. It goes to the steps of a restore as a variable, so
/// it holds nothing that a shell or a program could take for something else.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct BackupName(String);

/// The text cannot be the name of a backup.
#[derive(Debug, Error, PartialEq, Eq)]
#[error("the name of a backup holds only letters, digits and `. _ : + / -`, begins with a letter or a digit, and has at most {LONGEST} of them")]
pub struct NameError;

impl std::str::FromStr for BackupName {
    type Err = NameError;

    fn from_str(text: &str) -> Result<Self, NameError> {
        let allowed = |byte: u8| byte.is_ascii_alphanumeric() || b"._:+/-".contains(&byte);
        let good = text.len() <= LONGEST
            && text.bytes().all(allowed)
            && text
                .bytes()
                .next()
                .is_some_and(|first| first.is_ascii_alphanumeric());
        good.then(|| Self(text.to_owned())).ok_or(NameError)
    }
}

impl TryFrom<String> for BackupName {
    type Error = NameError;

    fn try_from(text: String) -> Result<Self, NameError> {
        text.parse()
    }
}

impl From<BackupName> for String {
    fn from(name: BackupName) -> Self {
        name.0
    }
}

impl std::fmt::Display for BackupName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl BackupName {
    /// As text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Why the backups cannot be listed.
#[derive(Debug, Error)]
pub enum PointsError {
    /// Nobody told Orcargo where the backups are.
    #[error("Orcargo does not know the backups of this stack: set `backup.list_command` for this environment")]
    NotKnown,
    /// The version in use is not known, so nothing can be compared with it.
    #[error("set `version_setting` for this environment: a backup is put back only while its version runs")]
    NoVersion,
    /// The env file could not be read.
    #[error("{0}")]
    Settings(String),
    /// The list could not be made.
    #[error("the backups cannot be listed: {0}")]
    List(String),
    /// What happened before is not known.
    #[error(transparent)]
    History(#[from] HistoryError),
}

/// One backup that is there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RestorePoint {
    /// Its name, which `orcargo restore` takes. For who may read the text of programs.
    pub name: ProgramText,
    /// When it was made, in seconds since 1970.
    pub time: u64,
    /// Its length, where that is known.
    pub bytes: Option<u64>,
    /// The version whose data it holds; nothing when that is not certain.
    pub version: Option<Version>,
    /// Why it cannot be put back now; nothing when it can.
    pub refused: Option<String>,
}

/// Every backup that is there, newest first.
#[derive(Debug, Serialize)]
pub struct RestorePoints {
    /// The version of this form.
    pub format: u32,
    /// The version in use, by the env file.
    pub version: Version,
    /// Why none of them can be put back now; nothing when some can.
    pub blocked: Option<String>,
    /// The backups.
    pub backups: Vec<RestorePoint>,
}

/// A backup before anything is known about its version.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Found {
    name: BackupName,
    time: u64,
    bytes: Option<u64>,
    /// The number of the update that made it, when its name says so.
    update: Option<u64>,
}

/// The steps that put a backup back, when the stack has them.
pub(crate) fn steps(stack: &Stack) -> Option<Vec<String>> {
    if backup::stops_app(stack) {
        return Some(vec![catalogue::restore_of_backup()]);
    }
    let steps = &stack.settings.backup.as_ref()?.restore;
    (!steps.is_empty()).then(|| steps.clone())
}

/// Lists the backups that are there, and says of each whether it can be put back now.
///
/// # Errors
/// Why they are not known.
pub fn list(stack: &Stack, machine: &dyn Machine) -> Result<RestorePoints, PointsError> {
    let setting = stack
        .settings
        .version_setting
        .as_ref()
        .ok_or(PointsError::NoVersion)?;
    let settings = probe::settings(stack, machine).map_err(PointsError::Settings)?;
    let current = version::current(&settings, setting)
        .map_err(|error| PointsError::Settings(error.to_string()))?;
    let own = !backup::stops_app(stack);
    let found = if own {
        listed(stack, machine, &settings)?
    } else {
        archives(stack, machine)?
    };
    let history = History::read(stack, machine)?;
    let mut backups: Vec<_> = found
        .into_iter()
        .map(|found| judge(found, own, &current, &history))
        .collect();
    backups.sort_by(|one, other| {
        (other.time, other.name.as_str()).cmp(&(one.time, one.name.as_str()))
    });
    Ok(RestorePoints {
        format: 1,
        blocked: blocked(stack, &history),
        version: current,
        backups,
    })
}

/// What `backup.list_command` lists.
fn listed(
    stack: &Stack,
    machine: &dyn Machine,
    settings: &Settings,
) -> Result<Vec<Found>, PointsError> {
    let command = stack
        .settings
        .backup
        .as_ref()
        .and_then(|backup| backup.list_command.as_deref())
        .ok_or(PointsError::NotKnown)?;
    let output = machine
        .run("sh", &["-c", command], Duration::from_mins(1))
        .map_err(|error| PointsError::List(error.to_string()))?;
    if !output.success {
        let said = message_of(settings, &output.stderr);
        return Err(PointsError::List(format!(
            "`backup.list_command` failed: {said}"
        )));
    }
    parse(&output.stdout).map_err(PointsError::List)
}

/// The newest backup of `backup.list_command`, whatever its version; nothing when there is none.
///
/// # Errors
/// Why they are not known.
pub(crate) fn newest(
    stack: &Stack,
    machine: &dyn Machine,
    settings: &Settings,
) -> Result<Option<BackupName>, PointsError> {
    let found = listed(stack, machine, settings)?;
    Ok(found
        .into_iter()
        .max_by(|one, other| (one.time, &one.name).cmp(&(other.time, &other.name)))
        .map(|found| found.name))
}

/// The finished archives of a catalogue app.
fn archives(stack: &Stack, machine: &dyn Machine) -> Result<Vec<Found>, PointsError> {
    let files = retention::finished(stack, machine)
        .map_err(|error| PointsError::List(error.kind().to_string()))?;
    files
        .into_iter()
        .map(|file| {
            Ok(Found {
                update: retention::update_number(&file.name),
                name: file
                    .name
                    .parse()
                    .map_err(|error: NameError| PointsError::List(error.to_string()))?,
                time: file.modified.as_secs(),
                bytes: Some(file.bytes),
            })
        })
        .collect()
}

/// Reads one backup from each line: its time, then its name. A line that is something else is an error, as a
/// backup that silently is not in the list looks like one that was never made.
fn parse(text: &str) -> Result<Vec<Found>, String> {
    let mut seen = BTreeSet::new();
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .enumerate()
        .map(|(at, line)| {
            let wrong = |why: &str| {
                format!(
                    "line {} of `backup.list_command` {why}",
                    at.saturating_add(1)
                )
            };
            let (time, name) = line
                .split_once(char::is_whitespace)
                .ok_or_else(|| wrong("must be `<seconds since 1970> <name>`"))?;
            let time = time
                .parse()
                .map_err(|_| wrong("does not begin with a time in seconds since 1970"))?;
            let name: BackupName = name
                .trim_start()
                .parse()
                .map_err(|error| wrong(&format!("has a name that cannot be used: {error}")))?;
            if !seen.insert(name.clone()) {
                return Err(wrong("has a name that was there before"));
            }
            Ok(Found {
                name,
                time,
                bytes: None,
                update: None,
            })
        })
        .collect()
}

/// Why nothing can be put back now, whatever the backup.
fn blocked(stack: &Stack, history: &History) -> Option<String> {
    if steps(stack).is_none() {
        return Some(
            "Orcargo has no steps that put a backup back: set `backup.restore` for this environment"
                .to_owned(),
        );
    }
    unsettled(history)
}

/// Why the version and the data cannot be chosen now: the last change of the version is not settled.
pub(crate) fn unsettled(history: &History) -> Option<String> {
    let open = history.attempts.last().filter(|last| !last.settled())?;
    Some(format!(
        "the last change of the version is not settled: {}. Finish it first, or go back with `orcargo rollback`",
        open.sentence()
    ))
}

fn judge(found: Found, own: bool, current: &Version, history: &History) -> RestorePoint {
    let version = made_with(&found, own, history);
    let refused = match &version {
        Err(why) => Some((*why).to_owned()),
        Ok(version) if version != current => Some(other_version(version, current, history)),
        Ok(_) => None,
    };
    RestorePoint {
        name: found.name.0.into(),
        time: found.time,
        bytes: found.bytes,
        version: version.ok(),
        refused,
    }
}

fn other_version(version: &Version, current: &Version, history: &History) -> String {
    let way = history
        .attempts
        .last()
        .filter(|last| last.kind == Kind::Update && last.before.is_some() && last.from == *version)
        .map(|_| {
            format!(
                ". `orcargo rollback --database restore` goes back to {version} with its data from before the update"
            )
        });
    format!(
        "it was made with {version}, and {current} is in use{}",
        way.unwrap_or_default()
    )
}

const NOT_WRITTEN: &str = "it is not written down with which version it was made";

/// The version whose data a backup holds, or why that is not certain.
///
/// For an own list, its time is believed. The time of a file changes when it is copied, so an archive of a
/// catalogue app must belong to a backup or an update that the history knows.
fn made_with(found: &Found, own: bool, history: &History) -> Result<Version, &'static str> {
    if let Some(number) = found.update {
        return history
            .attempts
            .iter()
            .find(|attempt| attempt.kind == Kind::Update && attempt.first == number)
            .map(|attempt| attempt.from.clone())
            .ok_or(NOT_WRITTEN);
    }
    let time = found.time;
    let recorded = history.backups.iter().rev().find(|backup| {
        backup.succeeded == Some(true)
            && backup.started <= time
            && backup.finished.is_some_and(|finished| time <= finished)
    });
    if recorded.is_none() && !own {
        return Err(NOT_WRITTEN);
    }
    if history.restore_open_at(time).is_some() {
        return Err(
            "it was made after a restore that did not finish, so its data may be only partly there",
        );
    }
    let by_history = running_at(history, time)?;
    // The env file at that moment knows of a version that somebody wrote there by hand.
    recorded
        .and_then(|backup| backup.version.clone())
        .or(by_history)
        .ok_or(NOT_WRITTEN)
}

/// The version whose data the stack held at a moment. `None` when the history does not reach back to it, and
/// an error when a change was in the way.
fn running_at(history: &History, time: u64) -> Result<Option<Version>, &'static str> {
    const UNSURE: &str =
        "it was made while a change of the version was not settled, so its data may be of either version";
    let Some(at) = history
        .attempts
        .iter()
        // One backup and the change after it can fall into the same second.
        .rposition(|attempt| attempt.started < time)
    else {
        // Before the first change that is known, the version was the one that this change left.
        return Ok(history
            .attempts
            .first()
            .filter(|first| first.kind == Kind::Update)
            .map(|first| first.from.clone()));
    };
    let Some(attempt) = history.attempts.get(at) else {
        return Ok(None);
    };
    let over = attempt.finished.is_some_and(|finished| finished <= time);
    let untouched =
        attempt.kind == Kind::Update && attempt.before.is_none_or(|before| time <= before);
    match attempt.ending {
        Some(Ending::Succeeded) if over => Ok(Some(attempt.to.clone())),
        Some(Ending::Restored) if over => Ok(Some(attempt.from.clone())),
        _ if untouched => Ok(Some(attempt.from.clone())),
        _ => Err(UNSURE),
    }
}

impl RestorePoints {
    /// The list for a terminal.
    #[must_use]
    pub fn text(&self, color: bool) -> String {
        let mut text = String::new();
        if self.backups.is_empty() {
            text.push_str("No backup is there yet. `orcargo backup` makes one.\n");
            return text;
        }
        let rows: Vec<[String; 5]> = self
            .backups
            .iter()
            .map(|one| {
                let can = one.refused.is_none() && self.blocked.is_none();
                let mark = if can { Outcome::Ok } else { Outcome::Warn };
                [
                    mark.mark().to_owned(),
                    utc(one.time),
                    one.version
                        .as_ref()
                        .map_or_else(|| "not known".to_owned(), ToString::to_string),
                    one.bytes
                        .map_or_else(|| "-".to_owned(), |bytes| Bytes(bytes).to_string()),
                    one.name.to_string(),
                ]
            })
            .collect();
        let mut shown = vec![vec!["", "Made", "Version", "Size", "Name"]];
        shown.extend(
            rows.iter()
                .map(|row| row.iter().map(String::as_str).collect()),
        );
        text.push_str(&table(&shown, color, None));
        text.push('\n');
        if let Some(why) = &self.blocked {
            let _: std::fmt::Result = writeln!(text, "None can be put back now: {why}.");
            return text;
        }
        for one in &self.backups {
            if let Some(why) = &one.refused {
                let _: std::fmt::Result = writeln!(text, "{}: {why}.", one.name);
            }
        }
        if self.backups.iter().any(|one| one.refused.is_none()) {
            if self.backups.iter().any(|one| one.refused.is_some()) {
                text.push('\n');
            }
            text.push_str(
                "Put one back with `orcargo restore <name>`. Everything written after it was made is then lost.\n",
            );
        }
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(time: u64) -> Found {
        Found {
            name: "one".parse().unwrap(),
            time,
            bytes: None,
            update: None,
        }
    }

    fn history(lines: &[&str]) -> History {
        History::parse(&lines.join("\n"))
    }

    const UPDATE: &str = r#"{"event":"started","time":100,"kind":"update","from":"1.0","to":"1.1","first":100,"before":null}"#;
    const TOUCHED: &str = r#"{"event":"database_touched","time":110}"#;
    const DONE: &str = r#"{"event":"finished","time":120,"ending":"succeeded","message":""}"#;
    const FAILED: &str = r#"{"event":"finished","time":120,"ending":"failed","message":"no"}"#;
    const TAKEN_BACK: &str =
        r#"{"event":"finished","time":120,"ending":"restored","message":"no"}"#;

    fn version_at(history: &History, time: u64) -> Option<String> {
        let version = made_with(&found(time), true, history).ok()?;
        Some(version.to_string())
    }

    #[test]
    fn a_backup_holds_the_data_of_the_version_that_ran() {
        let good = history(&[UPDATE, TOUCHED, DONE]);
        for (time, version) in [
            (50, Some("1.0")),
            (105, Some("1.0")),
            (110, Some("1.0")),
            // Between the migration and the end nobody knows what it holds.
            (115, None),
            (120, Some("1.1")),
            (500, Some("1.1")),
        ] {
            assert_eq!(version_at(&good, time).as_deref(), version, "{time}");
        }
        let failed = history(&[UPDATE, TOUCHED, FAILED]);
        assert_eq!(version_at(&failed, 109).as_deref(), Some("1.0"));
        assert_eq!(version_at(&failed, 500), None);
        let broken_off = history(&[UPDATE]);
        assert_eq!(version_at(&broken_off, 500).as_deref(), Some("1.0"));
        let taken_back = history(&[UPDATE, TAKEN_BACK]);
        assert_eq!(version_at(&taken_back, 500).as_deref(), Some("1.0"));
        assert_eq!(version_at(&history(&[]), 500), None);
    }

    #[test]
    fn the_version_in_the_env_file_at_that_moment_wins_over_the_history() {
        let made = r#"{"event":"backup_started","time":200,"by":null,"version":"1.2"}"#;
        let ended = r#"{"event":"backup_finished","time":210,"succeeded":true}"#;
        let good = history(&[UPDATE, TOUCHED, DONE, made, ended]);
        assert_eq!(version_at(&good, 205).as_deref(), Some("1.2"));
        assert_eq!(version_at(&good, 300).as_deref(), Some("1.1"));
        // Also where no change was ever written down.
        assert_eq!(
            version_at(&history(&[made, ended]), 205).as_deref(),
            Some("1.2")
        );
        // The env file names the new version after a failure, and the data can be of either.
        let failed = history(&[UPDATE, TOUCHED, FAILED, made, ended]);
        assert_eq!(version_at(&failed, 205), None);
    }

    #[test]
    fn an_archive_of_a_catalogue_app_must_belong_to_something_written_down() {
        let made = r#"{"event":"backup_started","time":200,"by":null}"#;
        let ended = r#"{"event":"backup_finished","time":210,"succeeded":true}"#;
        let known = history(&[UPDATE, TOUCHED, DONE, made, ended]);
        let version = |time, update| {
            let one = Found {
                update,
                ..found(time)
            };
            made_with(&one, false, &known).map(|version| version.to_string())
        };
        assert_eq!(version(205, None).as_deref(), Ok("1.1"));
        // A copy has the time at which it was copied.
        assert_eq!(version(300, None), Err(NOT_WRITTEN));
        // The archive of an update holds the version before it, whatever its time says.
        assert_eq!(version(300, Some(100)).as_deref(), Ok("1.0"));
        assert_eq!(version(300, Some(101)), Err(NOT_WRITTEN));
    }

    #[test]
    fn what_a_broken_restore_left_is_not_put_back() {
        let begun = r#"{"event":"restore_started","time":300,"backup":"one","made":200,"version":"1.1","kept":290}"#;
        let failed = r#"{"event":"restore_finished","time":310,"succeeded":false,"message":"no"}"#;
        let again = r#"{"event":"restore_started","time":400,"backup":"one","made":200,"version":"1.1","kept":null}"#;
        let good = r#"{"event":"restore_finished","time":410,"succeeded":true,"message":""}"#;
        let history = history(&[UPDATE, TOUCHED, DONE, begun, failed, again, good]);
        for (time, version) in [
            (290, Some("1.1")),
            (305, None),
            (350, None),
            (405, None),
            (410, Some("1.1")),
        ] {
            assert_eq!(version_at(&history, time).as_deref(), version, "{time}");
        }
    }

    #[test]
    fn the_own_list_is_read_whole_or_not_at_all() {
        let good = parse("100 a.sql\n\n  200\tdaily/b.sql \n").unwrap();
        let read: Vec<_> = good
            .iter()
            .map(|one| (one.time, one.name.as_str()))
            .collect();
        assert_eq!(read, [(100, "a.sql"), (200, "daily/b.sql")]);
        for wrong in [
            "100",
            "yesterday a.sql",
            "100 a b",
            "100 -rf",
            "100 $(id)",
            "100 a.sql\n200 a.sql",
        ] {
            assert!(parse(wrong).is_err(), "{wrong}");
        }
    }
}
