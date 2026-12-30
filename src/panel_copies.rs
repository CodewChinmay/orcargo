//! The storage of a panel: where `serve` sends a backup of the panel itself once a day, and where the backups of
//! its catalogue apps go that have no storage of their own.
//!
//! The panel keeps its files as a stack does, so its copies are sent, written down and told in the same way.

use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use thiserror::Error;

use crate::apps::FOLDER_PREFIX;
use crate::asker::Asker;
use crate::config::{Environment, Stack};
use crate::copies::{self, Copy, CopyError, Sent, Storage, Target};
use crate::history::{self, History, HistoryError};
use crate::lock::LockError;
use crate::machine::Machine;
use crate::panel_backup;
use crate::report::Finding;
use crate::units::Length;

/// The file with the storage, from the data folder. A backup of the panel takes it along.
pub(crate) const STORAGE: &str = ".orcargo/panel/backup-copy.env";
/// What every copy of a panel is called. The name of a stack has a `-`, so none is the same.
const HOST: &str = "panel";
/// Where the backup is written until it is sent.
const WORK: &str = "copy";
/// The time between two backups of the panel.
const EVERY: Duration = Duration::from_hours(24);
/// How old the last one may be. One that failed was tried again by then.
const MAX_AGE: Length = Length(Duration::from_hours(26));

/// Why the panel was not copied.
#[derive(Debug, Error)]
pub enum Error {
    /// The storage did not take it.
    #[error(transparent)]
    Copy(#[from] CopyError),
    /// There is no backup to send.
    #[error("the panel was not backed up: {0}")]
    Backup(#[from] panel_backup::Error),
    /// The backup cannot be written.
    #[error("cannot use {path}: {source}")]
    Folder {
        /// The folder.
        path: PathBuf,
        /// What went wrong.
        source: std::io::Error,
    },
}

impl From<LockError> for Error {
    fn from(error: LockError) -> Self {
        Self::Copy(error.into())
    }
}

impl From<HistoryError> for Error {
    fn from(error: HistoryError) -> Self {
        Self::Copy(error.into())
    }
}

/// The panel of a data folder, as something that keeps a history and a lock.
#[must_use]
pub fn own(data: &Path) -> Stack {
    Stack {
        name: "orcargo".to_owned(),
        environment: "panel".to_owned(),
        file: data.join("orcargo.yaml"),
        folder: data.to_owned(),
        settings: Environment::of("compose.yaml".into(), None),
    }
}

/// The file of the panel that made this app; nothing for a stack that no panel made.
pub(crate) fn choice_of(stack: &Stack) -> Option<PathBuf> {
    let name = stack.folder.file_name()?.to_str()?;
    let data = stack.folder.parent()?;
    name.starts_with(FOLDER_PREFIX).then(|| data.join(STORAGE))
}

/// Whether this panel has a storage.
#[must_use]
pub fn set(own: &Stack, machine: &dyn Machine) -> bool {
    machine.exists(&copies::choice_file(own))
}

fn target(env: PathBuf, folder: PathBuf) -> Target {
    Target {
        env,
        folder,
        host: HOST.to_owned(),
    }
}

/// Looks whether the storage in this file can be used, makes the repository when there is none, and keeps the
/// file. The answer is whether a new repository was made.
///
/// # Errors
/// Why it cannot be used; nothing is kept then.
pub fn init(own: &Stack, machine: &dyn Machine, given: &Path) -> Result<bool, CopyError> {
    let _lock = copies::hold(own)?;
    let storage = Storage::new(machine, target(given.to_owned(), own.folder.clone()))?;
    let new = storage.prepare()?;
    copies::keep(machine, given, &copies::choice_file(own))?;
    Ok(new)
}

/// Sends no more copies. What is in the storage stays there. The answer is whether there was one set.
///
/// # Errors
/// When the file cannot be removed.
pub fn stop(own: &Stack, machine: &dyn Machine) -> Result<bool, CopyError> {
    if !set(own, machine) {
        return Ok(false);
    }
    let _lock = copies::hold(own)?;
    let path = copies::choice_file(own);
    std::fs::remove_file(&path).map_err(|error| CopyError::Storage {
        reason: error.to_string(),
        path,
    })?;
    Ok(true)
}

/// Makes a backup of the panel, sends it, and removes it here again.
///
/// # Errors
/// Why there is no copy.
pub fn send(own: &Stack, machine: &dyn Machine, by: Option<Asker>) -> Result<Sent, Error> {
    if !set(own, machine) {
        return Err(CopyError::PanelNotSet.into());
    }
    copies::recorded(own, machine, by, || {
        let work = Work::new(history::folder(own).join(WORK))?;
        let storage = Storage::new(machine, target(copies::choice_file(own), work.0.clone()))?;
        let passphrase = storage.passphrase();
        panel_backup::make_to_send(&own.folder, &work.0, &passphrase, machine.now())?;
        Ok(storage.send()?)
    })
}

/// The folder with the backup that is being sent. It goes away with this.
struct Work(PathBuf);

impl Work {
    fn new(path: PathBuf) -> Result<Self, Error> {
        let wrong = |source| Error::Folder {
            path: path.clone(),
            source,
        };
        // A program that was killed may have left one. Nobody else writes into it, and the lock is held.
        match std::fs::remove_dir_all(&path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(wrong(error)),
            _ => {}
        }
        std::os::unix::fs::DirBuilderExt::mode(&mut std::fs::DirBuilder::new(), 0o700)
            .create(&path)
            .map_err(wrong)?;
        Ok(Self(path))
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        // What stays is sealed, and the next one removes it.
        drop(std::fs::remove_dir_all(&self.0));
    }
}

/// The file with the storage: the one that is given, or the one that the panel keeps.
fn storage_file(
    own: &Stack,
    machine: &dyn Machine,
    given: Option<&Path>,
) -> Result<PathBuf, CopyError> {
    match given {
        Some(file) => Ok(file.to_owned()),
        None if set(own, machine) => Ok(copies::choice_file(own)),
        None => Err(CopyError::PanelNotSet),
    }
}

/// The copies of the panel in the storage, newest first. With a file in `given` no panel has to be here.
///
/// # Errors
/// Why they are not known.
pub fn list(
    own: &Stack,
    machine: &dyn Machine,
    given: Option<&Path>,
) -> Result<Vec<Copy>, CopyError> {
    let env = storage_file(own, machine, given)?;
    Storage::new(machine, target(env, own.folder.clone()))?.copies()
}

/// Brings the backup of the panel in a copy into the folder `to`, which must be there; the newest when none is
/// named. With a file in `given` no panel has to be here, and nothing is written into the data folder.
///
/// # Errors
/// Why it did not come.
pub fn fetch(
    own: &Stack,
    machine: &dyn Machine,
    given: Option<&Path>,
    to: &Path,
    wanted: Option<&str>,
    show: &mut dyn FnMut(&str),
) -> Result<Copy, CopyError> {
    let env = storage_file(own, machine, given)?;
    // The file is for whoever puts the panel back, which can be somebody else than who ran it before.
    let folder = std::fs::metadata(to)
        .ok()
        .filter(std::fs::Metadata::is_dir)
        .ok_or_else(|| CopyError::NoFolder(to.to_owned()))?;
    let user = format!("{}:{}", folder.uid(), folder.gid());
    Storage::new(machine, target(env, to.to_owned()))?.fetch(wanted, &user, show)
}

/// Whether `serve` should send a backup of the panel now.
#[must_use]
pub fn due(own: &Stack, machine: &dyn Machine) -> bool {
    set(own, machine)
        && History::read(own, machine).is_ok_and(|history| wanted_now(&history, machine.now()))
}

fn wanted_now(history: &History, now: u64) -> bool {
    history.copies.last().is_none_or(|last| {
        let wait = if last.succeeded == Some(true) {
            EVERY
        } else {
            copies::AGAIN
        };
        copies::passed(last.started, now, wait)
    })
}

/// How the copies of the panel stand; nothing without a storage. The storage is not asked.
#[must_use]
pub fn finding(own: &Stack, machine: &dyn Machine) -> Option<Finding> {
    set(own, machine).then(|| copies::finding_of_panel(own, machine, MAX_AGE))
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;
    use crate::copies::tests::{Host, STORAGE as FILE};
    use crate::history::Event;
    use crate::report::Outcome;
    use crate::secret::Secret;
    use crate::store::Store;
    use crate::watch::Watcher;

    struct World {
        top: PathBuf,
        own: Stack,
        host: Host,
    }

    impl World {
        fn new(name: &str) -> Self {
            let top = std::env::temp_dir().join(format!(
                "orcargo-panel-copies-{}-{name}",
                std::process::id()
            ));
            std::fs::create_dir_all(&top).unwrap();
            let data = top.join("data");
            drop(Store::create(&data).unwrap());
            std::fs::write(top.join("given.env"), FILE).unwrap();
            Self {
                own: own(&data),
                host: Host::new(top.clone()),
                top,
            }
        }

        fn init(&self) -> Result<bool, CopyError> {
            init(&self.own, &self.host, &self.top.join("given.env"))
        }

        fn work(&self) -> PathBuf {
            history::folder(&self.own).join(WORK)
        }
    }

    impl Drop for World {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.top).unwrap();
        }
    }

    #[test]
    fn a_backup_of_the_panel_is_sent_sealed_and_leaves_nothing_here() {
        let world = World::new("send");
        let (own, host) = (&world.own, &world.host);
        assert!(matches!(
            send(own, host, None),
            Err(Error::Copy(CopyError::PanelNotSet))
        ));
        assert!(!due(own, host) && finding(own, host).is_none());
        host.looks.replace(vec!["12"]);
        world.init().unwrap_err();
        assert!(!set(own, host), "a storage that does not open is not kept");
        host.looks.replace(vec!["0"]);
        world.init().unwrap();
        let kept = std::fs::metadata(own.folder.join(STORAGE)).unwrap();
        assert_eq!(kept.permissions().mode() & 0o777, 0o600);
        assert!(due(own, host));

        // What a program that was killed left behind goes away too.
        std::fs::create_dir_all(world.work()).unwrap();
        std::fs::write(world.work().join("panel-1.orcargo"), "old").unwrap();
        send(own, host, None).unwrap();
        let ran = host.ran.borrow().join("\n");
        let sent = ran.lines().last().unwrap();
        assert!(
            sent.contains("panel-") && !sent.contains("panel-1.orcargo"),
            "{sent}"
        );
        assert!(sent.contains(r#"("ORCARGO_COPY_HOST", "panel")"#), "{sent}");
        assert!(!ran.contains("words of a passphrase"), "{ran}");
        assert!(!world.work().exists());
        assert!(!due(own, host));
        assert_eq!(finding(own, host).unwrap().outcome, Outcome::Ok);
        host.clock.set(100 + 25 * 3600);
        assert!(due(own, host));

        assert!(stop(own, host).unwrap() && !stop(own, host).unwrap());
        assert!(!due(own, host) && finding(own, host).is_none());
    }

    #[test]
    fn what_is_sent_opens_with_the_passphrase_of_the_storage() {
        let world = World::new("open");
        world.init().unwrap();
        let env = copies::choice_file(&world.own);
        let storage = Storage::new(&world.host, target(env, world.top.clone())).unwrap();
        let made = panel_backup::make_to_send(
            &world.own.folder,
            &history::folder(&world.own),
            &storage.passphrase(),
            7,
        )
        .unwrap();
        let known = Secret::from(b"words of a passphrase".to_vec());
        panel_backup::open(&made.path, &known).unwrap();
        // A person who asks for a file still may not put it into the folder it is a backup of.
        let inside = panel_backup::make(&world.own.folder, &world.own.folder, &known, 8);
        assert!(matches!(inside, Err(panel_backup::Error::Inside(_))));
    }

    #[test]
    fn one_that_failed_is_told_once_and_tried_again_each_hour() {
        let world = World::new("again");
        let (own, host) = (&world.own, &world.host);
        world.init().unwrap();
        host.good.set(false);
        send(own, host, None).unwrap_err();
        assert!(!world.work().exists());
        assert!(!due(own, host));
        let mut watcher = Watcher::of_app(own, host);
        let mut look = || watcher.look_only_at(finding(own, host).as_ref()).join("\n");
        assert_eq!(look(), "");
        let told = look();
        assert!(told.contains("🔴 backup copy: sending failed"), "{told}");
        assert_eq!(look(), "");
        host.clock.set(100 + 3700);
        assert!(due(own, host));
        host.good.set(true);
        send(own, host, None).unwrap();
        assert_eq!(look(), "");
        assert!(look().contains("🟢 backup copy: over"));
    }

    #[test]
    fn a_clock_that_went_back_holds_no_backup_up() {
        let mut text = String::new();
        for event in [
            Event::CopyStarted {
                time: 9000,
                by: None,
            },
            Event::CopyFinished {
                time: 9001,
                succeeded: true,
            },
        ] {
            text.push_str(&serde_json::to_string(&event).unwrap());
            text.push('\n');
        }
        let history = History::parse(&text);
        assert!(!wanted_now(&history, 9100));
        assert!(wanted_now(&history, 100));
    }
}
