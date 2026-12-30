//! The backup archives that a catalogue app keeps, and removing the older ones after a new backup
//! when its owner chose a number to keep.
//!
//! Only the folder that the backup script of a catalogue app writes is known here. For a backup
//! command that somebody else wrote, Orcargo does not know where the archives are and says
//! nothing about them. Nothing is removed until an owner chooses a number.

use std::io;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::config::Stack;
use crate::history::{self, Event, History};
use crate::lock;
use crate::machine::{Machine, Plain};
use crate::people::{Moment, SessionId};
use crate::report::{Finding, Outcome};
use crate::restore_drill::is_archive;
use crate::schedule::{self, At, Times};
use crate::stacks;
use crate::store::{AccessError, Number, Store, StoreError, What};
use crate::units::Bytes;
use crate::{act, backup};

/// Where the backup script of a catalogue app writes, below the folder of the app.
const FOLDER: &str = "backups";
/// The file with the choice, beside the history of the app.
const CHOICE: &str = "backups-kept";
const ALL: &str = "all";

/// The fewest archives that can be chosen. An archive is only known to be good once it was put
/// back, so the one made a moment ago is never the only one: the one before it stays as well.
pub const LEAST: u16 = 2;
/// The most that can be chosen: more than anybody keeps of full archives, and a typing mistake
/// is refused.
pub const MOST: u16 = 1000;

/// A number of newest archives to keep, between [`LEAST`] and [`MOST`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "u16", into = "u16")]
pub struct Newest(u16);

impl TryFrom<u16> for Newest {
    type Error = OutOfRange;

    fn try_from(number: u16) -> Result<Self, OutOfRange> {
        if (LEAST..=MOST).contains(&number) {
            Ok(Self(number))
        } else {
            Err(OutOfRange)
        }
    }
}

impl From<Newest> for u16 {
    fn from(newest: Newest) -> Self {
        newest.0
    }
}

/// The number is not one that can be chosen.
#[derive(Debug, Error, PartialEq, Eq)]
#[error("keep at least {LEAST} and at most {MOST} backups, or all of them")]
pub struct OutOfRange;

/// What an owner chose for one app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Keep {
    /// Nothing is ever removed. This holds until somebody chooses.
    All,
    /// After a new backup, only this many of the newest stay.
    Newest(Newest),
}

impl Keep {
    fn text(self) -> String {
        match self {
            Self::All => ALL.to_owned(),
            Self::Newest(newest) => newest.0.to_string(),
        }
    }

    fn parse(text: &str) -> Option<Self> {
        if text == ALL {
            return Some(Self::All);
        }
        let number: u16 = text.parse().ok()?;
        Newest::try_from(number).ok().map(Self::Newest)
    }
}

pub(crate) fn folder(stack: &Stack) -> PathBuf {
    stack.folder.join(FOLDER)
}

fn choice_file(stack: &Stack) -> PathBuf {
    history::folder(stack).join(CHOICE)
}

/// What was chosen for this app. A file that cannot be read or understood is an error, never a
/// number: nothing is removed then.
fn chosen(stack: &Stack, machine: &dyn Machine) -> Result<Keep, &'static str> {
    match machine.read(&choice_file(stack)) {
        Ok(text) => Keep::parse(text.trim()).ok_or("what was chosen to keep cannot be understood"),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Keep::All),
        Err(_) => Err("what was chosen to keep cannot be read"),
    }
}

/// Whether a name is one that the backup script gives a file it is still writing.
fn is_unfinished(name: &str) -> bool {
    name.strip_prefix(".partial.").is_some_and(|rest| {
        rest.len() == 8 && rest.bytes().all(|byte| byte.is_ascii_alphanumeric())
    })
}

/// The finished archives in the backup folder: regular files with a name of the backup script,
/// and something in them. Everything else there is somebody else's.
fn archives(files: Vec<Plain>) -> Vec<Plain> {
    files
        .into_iter()
        .filter(|file| file.bytes > 0 && is_archive(&file.name))
        .collect()
}

fn files(stack: &Stack, machine: &dyn Machine) -> io::Result<Vec<Plain>> {
    match machine.plain_files(&folder(stack)) {
        Ok(files) => Ok(files),
        // No backup was made yet.
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

/// The finished archives of a catalogue app; none when no backup was made yet.
pub(crate) fn finished(stack: &Stack, machine: &dyn Machine) -> io::Result<Vec<Plain>> {
    files(stack, machine).map(archives)
}

/// What the backup folder of a catalogue app holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Kept {
    /// How many finished archives.
    pub archives: usize,
    /// Their length together.
    pub bytes: u64,
    /// How many files a backup left that did not finish. Orcargo leaves them alone.
    pub unfinished: usize,
    /// Their length together.
    pub unfinished_bytes: u64,
}

impl Kept {
    fn of(files: &[Plain]) -> Self {
        let mut kept = Self::default();
        for file in files {
            if file.bytes > 0 && is_archive(&file.name) {
                kept.archives += 1;
                kept.bytes = kept.bytes.saturating_add(file.bytes);
            } else if is_unfinished(&file.name) {
                kept.unfinished += 1;
                kept.unfinished_bytes = kept.unfinished_bytes.saturating_add(file.bytes);
            }
        }
        kept
    }
}

/// How many archives this app keeps and how large they are, for `status`. Nothing for a stack
/// whose backup command Orcargo did not write: where that one keeps its archives is not known.
#[must_use]
pub fn finding(stack: &Stack, machine: &dyn Machine) -> Option<Finding> {
    const LABEL: &str = "backup archives";
    if !backup::stops_app(stack) {
        return None;
    }
    let kept = match files(stack, machine) {
        Ok(files) => Kept::of(&files),
        Err(error) => {
            let detail = format!("the backup folder cannot be read: {}", error.kind());
            return Some(Finding::new(LABEL, Outcome::Unknown, detail));
        }
    };
    let mut detail = format!("{}, {}", count(kept.archives), Bytes(kept.bytes));
    if kept.unfinished > 0 {
        let files = if kept.unfinished == 1 {
            "file"
        } else {
            "files"
        };
        detail = format!(
            "{detail}, and {} unfinished {files} of {} that Orcargo leaves alone",
            kept.unfinished,
            Bytes(kept.unfinished_bytes)
        );
    }
    let (outcome, rule) = match chosen(stack, machine) {
        Ok(Keep::All) => (
            Outcome::Ok,
            "all are kept, as no number was chosen".to_owned(),
        ),
        Ok(Keep::Newest(newest)) => (
            Outcome::Ok,
            format!("the newest {} stay after each backup", newest.0),
        ),
        Err(why) => (Outcome::Unknown, format!("{why}, so none is removed")),
    };
    Some(Finding::new(LABEL, outcome, format!("{detail}; {rule}")))
}

fn count(archives: usize) -> String {
    if archives == 1 {
        "1 archive".to_owned()
    } else {
        format!("{archives} archives")
    }
}

/// The backup that was made in this run, after which older ones may go.
#[derive(Debug, Clone, Copy)]
pub(crate) enum New {
    /// A backup made by itself, which began at this moment.
    Alone {
        /// When it began.
        since: u64,
    },
    /// The backup of an update that finished. Its archive is named after this moment.
    OfUpdate {
        /// When the first attempt of the update began.
        first: u64,
    },
}

/// What became of the older archives after a new backup.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Tidied {
    /// Nothing was asked for: no number was chosen, or it is not a catalogue app.
    NotAsked,
    /// A number was chosen, and nothing was removed this time.
    Skipped(String),
    /// Every archive beyond the number was looked at.
    Done {
        /// How many stay by the number that was chosen.
        newest: u16,
        /// The names that went away.
        removed: Vec<String>,
        /// Their length together.
        freed: u64,
        /// The names that could not be removed, and why.
        failed: Vec<(String, String)>,
    },
}

impl Tidied {
    /// What a person is told. A removal that failed is said here and nowhere else: the backup
    /// itself was made.
    pub(crate) fn lines(&self) -> Vec<String> {
        match self {
            Self::NotAsked => Vec::new(),
            Self::Skipped(why) => vec![format!("No older backup was removed: {why}.")],
            Self::Done {
                newest,
                removed,
                freed,
                failed,
            } => {
                let mut lines = Vec::new();
                if !removed.is_empty() {
                    lines.push(format!(
                        "Removed {} older backup{} ({}): the newest {newest} stay.",
                        removed.len(),
                        if removed.len() == 1 { "" } else { "s" },
                        Bytes(*freed)
                    ));
                }
                for (name, why) in failed {
                    lines.push(format!(
                        "The older backup {name} could not be removed: {why}. The new backup is good."
                    ));
                }
                lines
            }
        }
    }
}

fn update_archive(first: u64) -> String {
    format!("update-{first}.tar")
}

pub(crate) fn update_number(name: &str) -> Option<u64> {
    name.strip_prefix("update-")?
        .strip_suffix(".tar")?
        .parse()
        .ok()
}

/// The archives that go: everything older than the newest `keep`, except the names in `held`.
/// Newest is by the time of writing; the name decides between two of the very same moment.
fn surplus(mut archives: Vec<Plain>, keep: Newest, held: &[String]) -> Vec<Plain> {
    archives.sort_by(|one, other| (other.modified, &other.name).cmp(&(one.modified, &one.name)));
    archives
        .into_iter()
        .skip(usize::from(keep.0))
        .filter(|archive| !held.contains(&archive.name))
        .collect()
}

/// Removes the archives beyond the chosen number, after a backup that was made and verified in
/// this run. The caller holds the change lock of the stack.
///
/// Whatever the number is, these stay: the new archive, the archive that going back would put back for the last
/// change of version, and the update archive with the highest moment in its name, which is the
/// same one unless the history lost a line. Nothing is removed when the removal of the app has
/// begun, while a restore drill reads an archive, while the last restore did not finish, or when anything that this decision rests on
/// cannot be read. Only finished archives with a name of the backup script are removed, as
/// regular files directly in the backup folder; a link is never followed.
pub(crate) fn after(stack: &Stack, machine: &dyn Machine, new: New) -> Tidied {
    if !backup::stops_app(stack) {
        return Tidied::NotAsked;
    }
    let keep = match chosen(stack, machine) {
        Ok(Keep::All) => return Tidied::NotAsked,
        Ok(Keep::Newest(keep)) => keep,
        Err(why) => return Tidied::Skipped(why.to_owned()),
    };
    let skipped = |why: &str| Tidied::Skipped(why.to_owned());
    if act::removal_started(stack, machine) {
        return skipped("the removal of this app has begun");
    }
    if machine.locked(&history::folder(stack).join("restore-drill.lock")) {
        return skipped("a restore drill is reading an archive now");
    }
    let Ok(history) = History::read(stack, machine) else {
        return skipped(
            "the history cannot be read, so the backup that going back needs is not known",
        );
    };
    // The new archive can hold half of the data then, and an older one is what helps.
    if history.restore_open().is_some() {
        return skipped("the last restore did not finish, so an older archive may be needed");
    }
    let Ok(files) = files(stack, machine) else {
        return skipped("the backup folder cannot be read");
    };
    let archives = archives(files);
    // Held by name and not only by its time: after a clock that went back, the new archive looks
    // older than the ones before it.
    let mut held: Vec<String> = archives
        .iter()
        .filter(|archive| match new {
            New::Alone { since } => archive.modified.as_secs() >= since,
            New::OfUpdate { first } => archive.name == update_archive(first),
        })
        .map(|archive| archive.name.clone())
        .collect();
    if held.is_empty() {
        return skipped("the archive of the new backup was not found in the backup folder");
    }
    held.extend(
        history
            .attempts
            .last()
            .map(|last| update_archive(last.first)),
    );
    held.extend(
        archives
            .iter()
            .filter_map(|archive| update_number(&archive.name))
            .max()
            .map(update_archive),
    );
    let surplus = surplus(archives, keep, &held);
    if surplus.is_empty() {
        return Tidied::Done {
            newest: keep.0,
            removed: Vec::new(),
            freed: 0,
            failed: Vec::new(),
        };
    }
    // Written before the first one goes, so the file says what went away also after a crash.
    let event = Event::BackupsRemoved {
        time: machine.now(),
        names: surplus.iter().map(|archive| archive.name.clone()).collect(),
    };
    if history::write(stack, machine, &event).is_err() {
        return skipped("the history cannot be written");
    }
    let (mut removed, mut freed, mut failed) = (Vec::new(), 0_u64, Vec::new());
    for archive in surplus {
        match machine.remove_plain(&folder(stack), &archive.name) {
            Ok(()) => {
                freed = freed.saturating_add(archive.bytes);
                removed.push(archive.name);
            }
            Err(error) => failed.push((archive.name, error.kind().to_string())),
        }
    }
    Tidied::Done {
        newest: keep.0,
        removed,
        freed,
        failed,
    }
}

/// Why the archives of an app are not shown, or the choice not taken.
#[derive(Debug, Error)]
pub(crate) enum Error {
    #[error("the stack is not a managed app")]
    Missing,
    #[error("Orcargo does not know where this app keeps its backups: its backup command is not one that Orcargo wrote")]
    NotKnown,
    #[error("this app has entered removal")]
    Removing,
    #[error(transparent)]
    Access(#[from] AccessError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Lock(#[from] lock::LockError),
    #[error("the choice could not be written; nothing changed in what is kept")]
    Write,
}

/// What the page is told about the archives of one app.
#[derive(Debug, Serialize)]
pub(crate) struct Shown {
    /// How many finished archives there are; nothing when the folder cannot be read.
    archives: Option<usize>,
    /// Their length together; nothing when the folder cannot be read.
    bytes: Option<u64>,
    /// Files of a backup that did not finish, which Orcargo leaves alone.
    unfinished: Option<usize>,
    /// Their length together.
    unfinished_bytes: Option<u64>,
    /// How many of the newest stay after each backup; nothing when all are kept.
    keep: Option<Newest>,
    /// The choice cannot be read. Nothing is removed until it is made again.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    keep_unknown: bool,
    /// The fewest and the most that can be chosen.
    least: u16,
    most: u16,
    /// The times of the day, in UTC, at which a backup is made by itself; empty when none is, and nothing when
    /// the choice cannot be read.
    times: Option<Vec<At>>,
    /// When the next one is made by itself.
    next: Option<u64>,
}

fn app(store: &Store, number: Number) -> Result<Stack, Error> {
    if !store.managed_app(number)? {
        return Err(Error::Missing);
    }
    let listed =
        stacks::find_which(store, stacks::Which::Numbered(number)).map_err(|_| Error::Missing)?;
    let stack = listed.stack.ok_or(Error::NotKnown)?;
    if backup::stops_app(&stack) {
        Ok(stack)
    } else {
        Err(Error::NotKnown)
    }
}

/// The archives of a catalogue app made in the panel, and what was chosen to keep.
pub(crate) fn shown(store: &Store, machine: &dyn Machine, number: Number) -> Result<Shown, Error> {
    let stack = app(store, number)?;
    let kept = files(&stack, machine).ok().map(|files| Kept::of(&files));
    let chosen = chosen(&stack, machine);
    let times = schedule::times(&stack, machine);
    let next = match &times {
        Ok(Some(times)) => Some(times.next(machine.now())),
        Ok(None) | Err(_) => None,
    };
    Ok(Shown {
        archives: kept.map(|kept| kept.archives),
        bytes: kept.map(|kept| kept.bytes),
        unfinished: kept.map(|kept| kept.unfinished),
        unfinished_bytes: kept.map(|kept| kept.unfinished_bytes),
        keep: match chosen {
            Ok(Keep::Newest(newest)) => Some(newest),
            Ok(Keep::All) | Err(_) => None,
        },
        keep_unknown: chosen.is_err(),
        least: LEAST,
        most: MOST,
        times: times
            .ok()
            .map(|times| times.map_or_else(Vec::new, Vec::from)),
        next,
    })
}

/// Takes the choice of an owner who gave the password a moment ago, and writes it into the
/// activity. Nothing is removed here: that happens after the next backup that is made.
pub(crate) fn choose(
    store: &mut Store,
    machine: &dyn Machine,
    number: Number,
    session: SessionId,
    now: Moment,
    keep: Keep,
) -> Result<(), Error> {
    let choice = Choice {
        file: choice_file,
        text: format!("{}\n", keep.text()),
        what: What::BackupsKept,
        about: match keep {
            Keep::All => "all".to_owned(),
            Keep::Newest(newest) => format!("the newest {}", newest.0),
        },
    };
    write_down(store, machine, number, session, now, &choice)
}

/// The same for the times at which backups are made by themselves; nothing for none.
pub(crate) fn choose_times(
    store: &mut Store,
    machine: &dyn Machine,
    number: Number,
    session: SessionId,
    now: Moment,
    times: Option<&Times>,
) -> Result<(), Error> {
    let text = schedule::text(times);
    let choice = Choice {
        file: schedule::choice_file,
        what: What::BackupTimes,
        about: if times.is_some() { text.trim() } else { "none" }.to_owned(),
        text,
    };
    write_down(store, machine, number, session, now, &choice)
}

/// What an owner chose about the backups of an app.
struct Choice {
    /// Where it is kept.
    file: fn(&Stack) -> PathBuf,
    text: String,
    what: What,
    /// It in words, for the activity.
    about: String,
}

fn write_down(
    store: &mut Store,
    machine: &dyn Machine,
    number: Number,
    session: SessionId,
    now: Moment,
    choice: &Choice,
) -> Result<(), Error> {
    let stack = app(store, number)?;
    let _lock = lock::change(&stack)?;
    if act::removal_started(&stack, machine) {
        return Err(Error::Removing);
    }
    let path = (choice.file)(&stack);
    let new = match machine.read(&path) {
        Ok(_) => false,
        Err(error) if error.kind() == io::ErrorKind::NotFound => true,
        Err(_) => return Err(Error::Write),
    };
    let about = format!(
        "{number}: {} {}, {}",
        stack.name, stack.environment, choice.about
    );
    // The activity first: a choice that is in force is never one that nobody can see.
    store.change(|change| {
        let by = change.may_edit_app(session, now)?;
        if !change.managed_app(number)? {
            return Err(Error::Missing);
        }
        change.record(now, Some(&by), choice.what, &about)?;
        Ok(())
    })?;
    let written = if new {
        machine.create_private(&path, &choice.text)
    } else {
        machine.replace(&path, &choice.text)
    };
    written.map_err(|_| Error::Write)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "a panic here is the failure report")]

    use std::collections::BTreeMap;
    use std::path::Path;
    use std::sync::Mutex;
    use std::time::Duration;

    use super::*;
    use crate::catalogue::Recipe;
    use crate::config;
    use crate::machine::{Output, RunError};

    fn plain(name: &str, bytes: u64, modified: u64) -> Plain {
        Plain {
            name: name.to_owned(),
            bytes,
            modified: Duration::from_secs(modified),
        }
    }

    fn names(files: &[Plain]) -> Vec<&str> {
        files.iter().map(|file| file.name.as_str()).collect()
    }

    fn newest(number: u16) -> Newest {
        Newest::try_from(number).unwrap()
    }

    /// A machine that has only the files of one app.
    #[derive(Default)]
    struct Host {
        files: Mutex<Vec<Plain>>,
        texts: Mutex<BTreeMap<String, String>>,
        /// Names that cannot be removed.
        stuck: Vec<&'static str>,
        folder_fails: bool,
        drill: bool,
        did: Mutex<Vec<String>>,
    }

    impl Host {
        fn with(files: &[Plain], choice: Option<&str>) -> Self {
            let host = Self::default();
            *host.files.lock().unwrap() = files.to_vec();
            if let Some(choice) = choice {
                host.put(CHOICE, choice);
            }
            host
        }

        fn put(&self, name: &str, text: &str) {
            let mut texts = self.texts.lock().unwrap();
            texts.insert(name.to_owned(), text.to_owned());
        }

        fn text(&self, name: &str) -> Option<String> {
            self.texts.lock().unwrap().get(name).cloned()
        }

        fn left(&self) -> Vec<String> {
            let files = self.files.lock().unwrap();
            files.iter().map(|file| file.name.clone()).collect()
        }
    }

    fn name_of(path: &Path) -> String {
        path.file_name().unwrap().to_str().unwrap().to_owned()
    }

    impl Machine for Host {
        fn run(&self, _: &str, _: &[&str], _: Duration) -> Result<Output, RunError> {
            unreachable!("no program decides what is kept")
        }
        fn feed(&self, _: &str, _: &[&str], _: &str, _: Duration) -> Result<Output, RunError> {
            unreachable!("no program decides what is kept")
        }
        fn step(
            &self,
            _: &str,
            _: &[(&str, &str)],
            _: &mut dyn FnMut(&str),
        ) -> Result<bool, RunError> {
            unreachable!("no program decides what is kept")
        }
        fn read(&self, path: &Path) -> io::Result<String> {
            self.text(&name_of(path))
                .ok_or_else(|| io::ErrorKind::NotFound.into())
        }
        fn replace(&self, path: &Path, text: &str) -> io::Result<()> {
            self.put(&name_of(path), text);
            Ok(())
        }
        fn create(&self, _: &Path, _: &str) -> io::Result<()> {
            unreachable!("nothing is made here")
        }
        fn list(&self, _: &Path) -> io::Result<Vec<String>> {
            unreachable!("a list of names says too little about a file")
        }
        fn plain_files(&self, folder: &Path) -> io::Result<Vec<Plain>> {
            assert!(folder.ends_with(FOLDER), "{}", folder.display());
            if self.folder_fails {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            Ok(self.files.lock().unwrap().clone())
        }
        fn remove_plain(&self, folder: &Path, name: &str) -> io::Result<()> {
            assert!(folder.ends_with(FOLDER), "{}", folder.display());
            self.did.lock().unwrap().push(format!("remove {name}"));
            if self.stuck.contains(&name) {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            self.files.lock().unwrap().retain(|file| file.name != name);
            Ok(())
        }
        fn append(&self, path: &Path, line: &str) -> io::Result<()> {
            let name = name_of(path);
            let old = self.text(&name).unwrap_or_default();
            self.put(&name, &format!("{old}{line}\n"));
            self.did
                .lock()
                .unwrap()
                .push("write the history".to_owned());
            Ok(())
        }
        fn has_variable(&self, _: &str) -> bool {
            false
        }
        fn locked(&self, path: &Path) -> bool {
            self.drill && path.ends_with("restore-drill.lock")
        }
        fn wait(&self, _: Duration) {}
        fn exists(&self, path: &Path) -> bool {
            self.text(&name_of(path)).is_some()
        }
        fn port_in_use(&self, _: &str, _: u16) -> bool {
            false
        }
        fn now(&self) -> u64 {
            1_000
        }
    }

    fn stack_of(name: &str, settings: &str) -> Stack {
        let folder =
            std::env::temp_dir().join(format!("orcargo-kept-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join(config::FILE_NAME);
        let text = format!(
            "version: 1\nname: shop\nenvironments:\n  apps:\n    compose_file: compose.yaml\n    env_file: .env\n{settings}"
        );
        std::fs::write(&path, text).unwrap();
        let stack = config::load(&path, None).unwrap();
        std::fs::remove_dir_all(&folder).unwrap();
        stack
    }

    fn catalogue(name: &str) -> Stack {
        stack_of(name, &Recipe::Valkey.generate().unwrap().settings)
    }

    const STARTED: &str = r#"{"event":"started","time":300,"kind":"update","from":"1.0","to":"1.1","first":300,"before":null}"#;

    /// Five manual archives, oldest first, each written a hundred seconds after the one before.
    fn five() -> Vec<Plain> {
        (1..=5)
            .map(|n| plain(&format!("manual.AAAAAAA{n}"), 10, n * 100))
            .collect()
    }

    #[test]
    fn only_a_number_that_leaves_an_older_archive_can_be_chosen() {
        assert_eq!(Newest::try_from(0), Err(OutOfRange));
        assert_eq!(Newest::try_from(1), Err(OutOfRange));
        assert!(Newest::try_from(LEAST).is_ok() && Newest::try_from(MOST).is_ok());
        assert_eq!(Newest::try_from(MOST + 1), Err(OutOfRange));
        for text in ["", "1", "0", "-3", "3 ", "2.5", "many", "1001"] {
            assert_eq!(Keep::parse(text), None, "{text}");
        }
        assert_eq!(Keep::parse("all"), Some(Keep::All));
        assert_eq!(Keep::parse("3"), Some(Keep::Newest(newest(3))));
    }

    #[test]
    fn the_newest_stay_and_what_is_held_stays_whatever_the_number_is() {
        let mut archives = five();
        archives.push(plain("update-50.tar", 10, 50));
        let gone = surplus(archives.clone(), newest(2), &[]);
        assert_eq!(
            names(&gone),
            [
                "manual.AAAAAAA3",
                "manual.AAAAAAA2",
                "manual.AAAAAAA1",
                "update-50.tar"
            ]
        );
        let gone = surplus(archives, newest(2), &["update-50.tar".to_owned()]);
        assert!(!names(&gone).contains(&"update-50.tar"));
        assert_eq!(gone.len(), 3);
        assert_eq!(surplus(five(), newest(5), &[]), []);
        assert_eq!(surplus(five(), newest(9), &[]), []);
    }

    #[test]
    fn a_new_backup_stays_also_when_the_clock_went_back_before_it() {
        let stack = catalogue("clock");
        let mut files = five();
        files.push(plain("manual.NEWNEWNE", 10, 250));
        let host = Host::with(&files, Some("2\n"));
        after(&stack, &host, New::Alone { since: 250 });
        assert!(host.left().contains(&"manual.NEWNEWNE".to_owned()));
    }

    #[test]
    fn nothing_is_removed_until_a_number_is_chosen() {
        let stack = catalogue("off");
        for choice in [None, Some("all\n")] {
            let host = Host::with(&five(), choice);
            assert_eq!(
                after(&stack, &host, New::Alone { since: 500 }),
                Tidied::NotAsked
            );
            assert_eq!(host.left().len(), 5);
            assert!(host.did.lock().unwrap().is_empty());
        }
    }

    #[test]
    fn after_a_new_backup_only_the_newest_stay_and_the_history_says_first_what_goes() {
        let stack = catalogue("on");
        let host = Host::with(&five(), Some("3\n"));
        let tidied = after(&stack, &host, New::Alone { since: 500 });
        assert_eq!(
            host.left(),
            ["manual.AAAAAAA3", "manual.AAAAAAA4", "manual.AAAAAAA5"]
        );
        assert_eq!(
            *host.did.lock().unwrap(),
            [
                "write the history",
                "remove manual.AAAAAAA2",
                "remove manual.AAAAAAA1"
            ]
        );
        let history = host.text("history.jsonl").unwrap();
        assert!(
            history.contains(r#""event":"backups_removed","time":1000,"names":["manual.AAAAAAA2","manual.AAAAAAA1"]"#),
            "{history}"
        );
        assert_eq!(
            tidied.lines(),
            ["Removed 2 older backups (0 MB): the newest 3 stay."]
        );
        // An older Orcargo, and this one, read on past the new line.
        assert_eq!(History::read(&stack, &host).unwrap().attempts, []);
    }

    #[test]
    fn nothing_is_removed_while_the_last_restore_did_not_finish() {
        let stack = catalogue("half");
        let host = Host::with(&five(), Some("2\n"));
        host.put("history.jsonl", r#"{"event":"restore_started","time":450,"backup":"a","made":1,"version":"1.0","kept":null}"#);
        let tidied = after(&stack, &host, New::Alone { since: 500 });
        assert!(
            matches!(&tidied, Tidied::Skipped(why) if why.contains("restore")),
            "{tidied:?}"
        );
        assert_eq!(host.left().len(), 5);
    }

    #[test]
    fn nothing_is_removed_when_the_new_archive_is_not_there() {
        let stack = catalogue("missing");
        let host = Host::with(&five(), Some("2\n"));
        // The newest file was written before this backup began.
        let tidied = after(&stack, &host, New::Alone { since: 501 });
        assert!(
            matches!(&tidied, Tidied::Skipped(why) if why.contains("not found")),
            "{tidied:?}"
        );
        let tidied = after(&stack, &host, New::OfUpdate { first: 300 });
        assert!(matches!(tidied, Tidied::Skipped(_)));
        assert_eq!(host.left().len(), 5);
        assert!(host.did.lock().unwrap().is_empty());
    }

    #[test]
    fn the_archive_that_going_back_needs_stays_also_when_it_is_the_oldest() {
        let stack = catalogue("held");
        let mut files = five();
        files.insert(0, plain("update-300.tar", 10, 10));
        files.insert(0, plain("update-200.tar", 10, 5));
        let host = Host::with(&files, Some("2\n"));
        host.put("history.jsonl", &format!("{STARTED}\n"));
        after(&stack, &host, New::Alone { since: 500 });
        assert_eq!(
            host.left(),
            ["update-300.tar", "manual.AAAAAAA4", "manual.AAAAAAA5"]
        );

        // Without a line in the history, the update archive with the latest name still stays.
        let host = Host::with(&files, Some("2\n"));
        after(&stack, &host, New::Alone { since: 500 });
        assert_eq!(
            host.left(),
            ["update-300.tar", "manual.AAAAAAA4", "manual.AAAAAAA5"]
        );

        // After an update that finished, its own archive is the one.
        let host = Host::with(&files, Some("2\n"));
        host.put("history.jsonl", &format!("{STARTED}\n"));
        let tidied = after(&stack, &host, New::OfUpdate { first: 300 });
        assert!(matches!(tidied, Tidied::Done { .. }));
        assert!(host.left().contains(&"update-300.tar".to_owned()));
    }

    #[test]
    fn only_finished_archives_of_the_script_are_counted_and_removed() {
        let stack = catalogue("foreign");
        let mut files = five();
        files.extend([
            plain("latest", 11, 1),
            plain("notes.txt", 500, 1),
            plain("manual.tar", 500, 1),
            plain("update-12.tar.gz", 500, 1),
            plain("manual.AAAAAAAAA", 500, 1),
            plain(".partial.BBBBBBBB", 700, 1),
            // What `mktemp` made before a backup failed: empty, so no archive.
            plain("manual.CCCCCCCC", 0, 900),
            plain("manual.DDDDDDDD", 0, 901),
        ]);
        let kept = Kept::of(&files);
        assert_eq!((kept.archives, kept.bytes), (5, 50));
        assert_eq!((kept.unfinished, kept.unfinished_bytes), (1, 700));

        let host = Host::with(&files, Some("2\n"));
        after(&stack, &host, New::Alone { since: 500 });
        let left = host.left();
        // The empty files are newer than every archive and take no place among the newest two.
        assert!(left.contains(&"manual.AAAAAAA4".to_owned()), "{left:?}");
        assert!(left.contains(&"manual.AAAAAAA5".to_owned()), "{left:?}");
        assert_eq!(left.len(), 2 + 8, "{left:?}");
    }

    #[test]
    fn a_removal_that_fails_is_told_and_the_others_still_go() {
        let stack = catalogue("stuck");
        let mut host = Host::with(&five(), Some("2\n"));
        host.stuck = vec!["manual.AAAAAAA3"];
        let tidied = after(&stack, &host, New::Alone { since: 500 });
        assert_eq!(
            host.left(),
            ["manual.AAAAAAA3", "manual.AAAAAAA4", "manual.AAAAAAA5"]
        );
        let lines = tidied.lines();
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(lines[0].starts_with("Removed 2 older backups"), "{lines:?}");
        assert!(
            lines[1].contains("manual.AAAAAAA3 could not be removed")
                && lines[1].ends_with("The new backup is good."),
            "{lines:?}"
        );
    }

    type Spoil = fn(&mut Host);

    #[test]
    fn nothing_is_removed_when_something_it_rests_on_is_not_known() {
        let stack = catalogue("unknown");
        let cases: [(&str, Spoil); 4] = [
            ("cannot be understood", |host| host.put(CHOICE, "1\n")),
            ("removal", |host| host.put("removal-started", "900")),
            ("restore drill", |host| host.drill = true),
            ("backup folder", |host| host.folder_fails = true),
        ];
        for (word, spoil) in cases {
            let mut host = Host::with(&five(), Some("2\n"));
            spoil(&mut host);
            let tidied = after(&stack, &host, New::Alone { since: 500 });
            assert!(
                matches!(&tidied, Tidied::Skipped(why) if why.contains(word)),
                "{word}: {tidied:?}"
            );
            assert!(host.did.lock().unwrap().is_empty(), "{word}");
        }
    }

    #[test]
    fn a_stack_with_a_backup_command_of_its_own_is_left_alone_and_not_shown() {
        let own =
            "    backup: {max_age: 1d, last_backup_command: ./last.sh, command: ./backup.sh}\n";
        let stack = stack_of("own", own);
        let host = Host::with(&five(), Some("2\n"));
        assert_eq!(
            after(&stack, &host, New::Alone { since: 500 }),
            Tidied::NotAsked
        );
        assert_eq!(host.left().len(), 5);
        assert!(finding(&stack, &host).is_none());
    }

    #[test]
    fn status_says_how_many_and_how_large_and_never_guesses() {
        let stack = catalogue("status");
        let mut files = vec![
            plain("manual.AAAAAAA1", 1_500_000_000, 1),
            plain("update-7.tar", 700_000_000, 2),
        ];
        let host = Host::with(&files, None);
        let found = finding(&stack, &host).unwrap();
        assert_eq!(found.outcome, Outcome::Ok);
        assert_eq!(
            found.detail.to_string(),
            "2 archives, 2.2 GB; all are kept, as no number was chosen"
        );

        files.push(plain(".partial.BBBBBBBB", 300_000_000, 3));
        let host = Host::with(&files, Some("4\n"));
        assert_eq!(
            finding(&stack, &host).unwrap().detail.to_string(),
            "2 archives, 2.2 GB, and 1 unfinished file of 300 MB that Orcargo leaves alone; the newest 4 stay after each backup"
        );

        let host = Host::with(&files, Some("soon\n"));
        let found = finding(&stack, &host).unwrap();
        assert_eq!(found.outcome, Outcome::Unknown);
        assert!(found.detail.to_string().ends_with("so none is removed"));

        let mut host = Host::with(&files, None);
        host.folder_fails = true;
        let found = finding(&stack, &host).unwrap();
        assert_eq!(found.outcome, Outcome::Unknown);
        assert!(found
            .detail
            .to_string()
            .starts_with("the backup folder cannot be read"));
    }
}
