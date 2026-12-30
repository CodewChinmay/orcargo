//! When backups are made by themselves, and whether the last one was.
//!
//! A schedule is a list of times of the day in UTC. This module decides and touches nothing, except that it
//! reads what an owner chose for an app made in the panel. `watch` and `serve` start what is due.

use std::fmt;
use std::io;
use std::path::PathBuf;
use std::str::FromStr;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::config::Stack;
use crate::history::{self, Backup, History};
use crate::machine::Machine;
use crate::report::{Finding, Outcome};
use crate::time::utc;

/// The name of what `status` and the alerts say about the schedule.
pub(crate) const LABEL: &str = "backup schedule";
/// The file with the choice for an app made in the panel, beside its history.
const CHOICE: &str = "backup-times";
/// The most times of a day.
const MOST: usize = 24;
const DAY: u64 = 86_400;
/// How late a backup may still begin. Later it could stop an application in the middle of the day, so a person
/// is told instead.
const LATE: Duration = Duration::from_hours(1);

/// A time of the day in UTC, written like `02:30`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct At {
    /// Below 1,440.
    minute: u16,
}

/// What is not a schedule.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum ScheduleError {
    /// Not a time of the day.
    #[error("`{0}` is not a time of the day; write it like \"02:30\", in UTC and with quotes")]
    Time(String),
    /// No time, or too many.
    #[error("a backup schedule has 1 to {MOST} times of the day")]
    Count,
}

impl FromStr for At {
    type Err = ScheduleError;

    fn from_str(text: &str) -> Result<Self, ScheduleError> {
        let two = |part: &str, below: u16| {
            (part.len() == 2 && part.bytes().all(|byte| byte.is_ascii_digit()))
                .then(|| part.parse::<u16>().ok())
                .flatten()
                .filter(|number| *number < below)
        };
        text.split_once(':')
            .and_then(|(hour, minute)| Some((two(hour, 24)?, two(minute, 60)?)))
            .map(|(hour, minute)| Self {
                minute: hour * 60 + minute,
            })
            .ok_or_else(|| ScheduleError::Time(text.to_owned()))
    }
}

impl TryFrom<String> for At {
    type Error = ScheduleError;

    fn try_from(text: String) -> Result<Self, ScheduleError> {
        text.parse()
    }
}

impl From<At> for String {
    fn from(at: At) -> Self {
        at.to_string()
    }
}

impl fmt::Display for At {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{:02}:{:02}", self.minute / 60, self.minute % 60)
    }
}

/// The times of a day at which a backup is made: at least one, in order, each once.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "Vec<At>", into = "Vec<At>")]
pub struct Times(Vec<At>);

impl TryFrom<Vec<At>> for Times {
    type Error = ScheduleError;

    fn try_from(mut times: Vec<At>) -> Result<Self, ScheduleError> {
        times.sort_unstable();
        times.dedup();
        if (1..=MOST).contains(&times.len()) {
            Ok(Self(times))
        } else {
            Err(ScheduleError::Count)
        }
    }
}

impl From<Times> for Vec<At> {
    fn from(times: Times) -> Self {
        times.0
    }
}

impl fmt::Display for Times {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (place, at) in self.0.iter().enumerate() {
            let before = if place == 0 { "" } else { ", " };
            write!(formatter, "{before}{at}")?;
        }
        Ok(())
    }
}

impl Times {
    /// The moments of the day before `now`, of its day and of the next one, in order.
    fn around(&self, now: u64) -> impl Iterator<Item = u64> + '_ {
        let today = now / DAY;
        (today.saturating_sub(1)..=today.saturating_add(1)).flat_map(|day| {
            self.0
                .iter()
                .map(move |at| day.saturating_mul(DAY) + u64::from(at.minute) * 60)
        })
    }

    /// The last moment that has come; the beginning of 1970 has none before it.
    fn last(&self, now: u64) -> u64 {
        self.around(now)
            .take_while(|moment| *moment <= now)
            .last()
            .unwrap_or(0)
    }

    /// The next moment.
    #[must_use]
    pub fn next(&self, now: u64) -> u64 {
        self.around(now)
            .find(|moment| *moment > now)
            .unwrap_or(u64::MAX)
    }
}

/// How the schedule stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum State {
    /// Nothing was to be made since the schedule was first seen.
    Waiting,
    /// A backup should begin now, for this moment.
    Due(u64),
    /// The one for this moment does not begin while the last change of the version, or the last restore, did not
    /// end well.
    Unsettled(u64),
    /// It began at this moment and was good.
    Made(u64),
    /// It began at this moment and failed.
    Failed(u64),
    /// It began at this moment and has no end: it runs, or it broke off.
    Open(u64),
    /// Nothing began for this moment, and now it is too late.
    Missed(u64),
}

/// Decides how a schedule stands. `since` is when it was first seen, so a new schedule has missed nothing, and
/// `every` is the time between two looks. Any backup made by itself counts, also one that a person ordered.
pub(crate) fn state(
    times: &Times,
    since: u64,
    every: Duration,
    history: &History,
    now: u64,
) -> State {
    let moment = times.last(now);
    let made = |backup: &&Backup| backup.started >= moment;
    if let Some(backup) = history.backups.last().filter(made) {
        return match backup.succeeded {
            Some(true) => State::Made(backup.started),
            Some(false) => State::Failed(backup.started),
            None => State::Open(backup.started),
        };
    }
    if moment < since {
        return State::Waiting;
    }
    // A backup command may write over the only good backup, and nobody looks at this one.
    let changing = history.attempts.last().is_some_and(|last| !last.settled());
    if changing || history.restore_open().is_some() {
        return State::Unsettled(moment);
    }
    // Two looks fit in, however seldom somebody looks.
    let late = LATE.max(every.saturating_mul(2)).as_secs();
    if now.saturating_sub(moment) <= late {
        State::Due(moment)
    } else {
        State::Missed(moment)
    }
}

impl State {
    /// What to tell about it.
    pub(crate) fn finding(self, times: &Times, now: u64) -> Finding {
        let next = format!("the next one is at {}", utc(times.next(now)));
        let (outcome, detail) = match self {
            Self::Waiting => (Outcome::Ok, next),
            Self::Made(at) => (Outcome::Ok, format!("made {}; {next}", utc(at))),
            Self::Due(at) => (
                Outcome::Unknown,
                format!("the one of {} is about to begin", utc(at)),
            ),
            Self::Open(at) => (
                Outcome::Unknown,
                format!("the one that began {} runs, or broke off", utc(at)),
            ),
            Self::Failed(at) => (
                Outcome::Fail,
                format!("the one that began {} failed; {next}", utc(at)),
            ),
            Self::Missed(at) => (
                Outcome::Fail,
                format!("the one of {} was missed; {next}", utc(at)),
            ),
            Self::Unsettled(at) => (
                Outcome::Fail,
                format!(
                    "the one of {} waits for a person: the last change of the version, or the last restore, did not end well",
                    utc(at)
                ),
            ),
        };
        Finding::new(LABEL, outcome, detail)
    }
}

pub(crate) fn choice_file(stack: &Stack) -> PathBuf {
    history::folder(stack).join(CHOICE)
}

/// Reads the text of [`choice_file`]; nothing when no backup is to be made by itself.
fn parse(text: &str) -> Result<Option<Times>, ScheduleError> {
    if text.trim().is_empty() {
        return Ok(None);
    }
    let times: Result<Vec<At>, _> = text.split_whitespace().map(str::parse).collect();
    Times::try_from(times?).map(Some)
}

/// The text for [`choice_file`].
pub(crate) fn text(times: Option<&Times>) -> String {
    let times = times.map_or_else(String::new, |times| times.to_string().replace(',', ""));
    times + "\n"
}

/// The times at which backups of this stack are made by themselves: those of its settings file, or for an app
/// made in the panel those that its owner chose.
///
/// # Errors
/// When the choice cannot be read or understood. It is then not known whether backups are wanted.
pub(crate) fn times(stack: &Stack, machine: &dyn Machine) -> Result<Option<Times>, &'static str> {
    let Some(backup) = &stack.settings.backup else {
        return Ok(None);
    };
    if let Some(times) = &backup.schedule {
        return Ok(Some(times.clone()));
    }
    match machine.read(&choice_file(stack)) {
        Ok(text) => parse(&text).map_err(|_| "the times that were chosen cannot be understood"),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err("the times that were chosen cannot be read"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIDNIGHT: u64 = 1_800_000_000 / DAY * DAY;
    const MINUTE: Duration = Duration::from_mins(1);

    fn times(all: &[&str]) -> Times {
        let all: Result<Vec<At>, _> = all.iter().map(|at| at.parse()).collect();
        Times::try_from(all.unwrap()).unwrap()
    }

    fn at(hour: u64, minute: u64) -> u64 {
        MIDNIGHT + hour * 3_600 + minute * 60
    }

    fn backup(started: u64, succeeded: Option<bool>) -> History {
        let begun = format!(r#"{{"event":"backup_started","time":{started},"by":null}}"#);
        let ended = succeeded.map_or_else(String::new, |good| {
            format!(r#"{{"event":"backup_finished","time":{started},"succeeded":{good}}}"#)
        });
        History::parse(&format!("{begun}\n{ended}"))
    }

    #[test]
    fn only_a_time_of_the_day_is_taken() {
        for good in ["00:00", "02:30", "23:59"] {
            assert_eq!(good.parse::<At>().unwrap().to_string(), good);
        }
        for bad in [
            "", "2:30", "24:00", "02:60", "02:30:00", "+2:30", "0230", "02:3०", " 02:30",
        ] {
            assert_eq!(bad.parse::<At>(), Err(ScheduleError::Time(bad.to_owned())));
        }
        assert_eq!(Times::try_from(Vec::new()), Err(ScheduleError::Count));
        assert_eq!(
            times(&["14:00", "02:30", "14:00"]).to_string(),
            "02:30, 14:00"
        );
    }

    #[test]
    fn the_last_and_the_next_moment_cross_midnight() {
        let times = times(&["02:30", "14:00"]);
        for (now, last, next) in [
            (at(2, 29), at(14, 0) - DAY, at(2, 30)),
            (at(2, 30), at(2, 30), at(14, 0)),
            (at(13, 59), at(2, 30), at(14, 0)),
            (at(23, 59), at(14, 0), at(2, 30) + DAY),
        ] {
            assert_eq!((times.last(now), times.next(now)), (last, next));
        }
        // The first day there is.
        assert_eq!(times.last(60), 0);
    }

    #[test]
    fn a_backup_is_due_for_an_hour_and_then_missed() {
        let times = times(&["02:30"]);
        let none = History::default();
        let look = |now| state(&times, 0, MINUTE, &none, now);
        assert_eq!(look(at(2, 30)), State::Due(at(2, 30)));
        assert_eq!(look(at(3, 30)), State::Due(at(2, 30)));
        assert_eq!(look(at(3, 31)), State::Missed(at(2, 30)));
        // Until the next one, which is again due.
        assert_eq!(look(at(2, 29) + DAY), State::Missed(at(2, 30)));
        assert_eq!(look(at(2, 30) + DAY), State::Due(at(2, 30) + DAY));
        // Who looks every two hours would find every one of them missed.
        let seldom = Duration::from_hours(2);
        let late = state(&times, 0, seldom, &none, at(4, 29));
        assert_eq!(late, State::Due(at(2, 30)));
    }

    #[test]
    fn a_new_schedule_has_missed_nothing() {
        let (times, none) = (times(&["02:30"]), History::default());
        let look = |now| state(&times, at(9, 0), MINUTE, &none, now);
        assert_eq!(look(at(9, 0)), State::Waiting);
        assert_eq!(look(at(2, 30) + DAY), State::Due(at(2, 30) + DAY));
    }

    #[test]
    fn the_last_backup_since_the_moment_decides() {
        let times = times(&["02:30"]);
        let look = |history: &History| state(&times, 0, MINUTE, history, at(9, 0));
        let began = at(2, 31);
        assert_eq!(look(&backup(began, Some(true))), State::Made(began));
        assert_eq!(look(&backup(began, Some(false))), State::Failed(began));
        assert_eq!(look(&backup(began, None)), State::Open(began));
        // One of the evening before is not the one of the night.
        let early = backup(at(2, 29), Some(true));
        assert_eq!(look(&early), State::Missed(at(2, 30)));
    }

    #[test]
    fn nothing_begins_while_the_last_change_waits_for_a_person() {
        let times = times(&["02:30"]);
        let begun = r#"{"event":"started","time":1,"kind":"update","from":"1.0","to":"1.1","first":1,"before":null}"#;
        let open = History::parse(begun);
        assert_eq!(open.attempts.len(), 1);
        let look = |history: &History| state(&times, 0, MINUTE, history, at(2, 31));
        assert_eq!(look(&open), State::Unsettled(at(2, 30)));
        let ended = r#"{"event":"finished","time":2,"ending":"succeeded","message":""}"#;
        let settled = History::parse(&format!("{begun}\n{ended}"));
        assert_eq!(look(&settled), State::Due(at(2, 30)));
        // Half of the data is nothing to back up either.
        let begun = r#"{"event":"restore_started","time":3,"backup":"a","made":1,"version":"1.0","kept":null}"#;
        assert_eq!(look(&History::parse(begun)), State::Unsettled(at(2, 30)));
        let ended = r#"{"event":"restore_finished","time":4,"succeeded":true,"message":""}"#;
        let good = History::parse(&format!("{begun}\n{ended}"));
        assert_eq!(look(&good), State::Due(at(2, 30)));
    }

    #[test]
    fn what_is_written_for_an_app_is_read_again() {
        let two = times(&["02:30", "14:00"]);
        assert_eq!(text(Some(&two)), "02:30 14:00\n");
        assert_eq!(parse(&text(Some(&two))), Ok(Some(two)));
        assert_eq!(parse(&text(None)), Ok(None));
        assert!(parse("soon").is_err());
    }
}
