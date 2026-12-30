//! The storage of a panel: where `serve` sends a backup of the panel itself once a day, and where the backups of
//! its catalogue apps go that have no storage of their own.
//!
//! The panel keeps its files as a stack does, so its copies are sent, written down and told in the same way.

use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;
use thiserror::Error;

use crate::apps::FOLDER_PREFIX;
use crate::asker::Asker;
use crate::config::{Environment, Stack};
use crate::copies::{self, Copy, CopyError, Sent, Storage, Target};
use crate::history::{self, History, HistoryError};
use crate::lock::LockError;
use crate::machine::Machine;
use crate::panel_backup;
use crate::report::{Finding, Outcome};
use crate::units::Length;

/// The file with the storage, from the data folder. A backup of the panel takes it along.
pub(crate) const STORAGE: &str = ".orcargo/panel/backup-copy.env";
/// What every copy of a panel is called. The name of a stack has a `-`, so none is the same.
const HOST: &str = "panel";
/// Where the backup is written until it is sent.
const WORK: &str = "copy";
/// The file with a storage that is being tried.
const TRIED: &str = "backup-copy.new.env";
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
        since: None,
    }
}

/// The history of the copies in the storage that is set now.
fn history_now(own: &Stack, machine: &dyn Machine) -> Result<History, HistoryError> {
    let since = copies::kept_since(machine, &copies::choice_file(own));
    copies::history_since(own, machine, since)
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
        && history_now(own, machine).is_ok_and(|history| wanted_now(&history, machine.now()))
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
    if !set(own, machine) {
        return None;
    }
    Some(match history_now(own, machine) {
        Ok(history) => copies::finding_of_panel(own, machine, &history, MAX_AGE),
        Err(_) => Finding::new(
            copies::LABEL,
            Outcome::Unknown,
            "the history cannot be read",
        ),
    })
}

/// How the copies of the panel stand, for the page.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Standing {
    /// When the last good one was sent; nothing before the first.
    pub(crate) sent: Option<u64>,
    /// Whether one is being sent now.
    pub(crate) sending: bool,
    /// What is wrong, when something is.
    pub(crate) problem: Option<String>,
}

/// Nothing without a storage. The storage is not asked.
pub(crate) fn standing(own: &Stack, machine: &dyn Machine) -> Option<Standing> {
    let finding = finding(own, machine)?;
    let history = history_now(own, machine).unwrap_or_default();
    let good = history
        .copies
        .iter()
        .rfind(|copy| copy.succeeded == Some(true));
    Some(Standing {
        sent: good.and_then(|copy| copy.finished),
        sending: copies::sending(own, machine),
        problem: (finding.outcome != Outcome::Ok).then(|| finding.detail.into_string()),
    })
}

/// A storage as a person gives it on the page.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Given {
    address: String,
    bucket: String,
    folder: String,
    #[serde(default)]
    region: String,
    key: String,
    secret: String,
    passphrase: String,
}

impl Given {
    /// The file with the storage.
    ///
    /// # Errors
    /// Which field cannot be right, without what was in it.
    pub(crate) fn file(&self) -> Result<String, &'static str> {
        let address = self.address.trim_end_matches('/');
        let host = address
            .strip_prefix("https://")
            .or_else(|| address.strip_prefix("http://"));
        let word = |text: &str, more: &[u8]| {
            !text.is_empty()
                && text.len() <= 200
                && text
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || more.contains(&byte))
        };
        if !host.is_some_and(|host| word(host, b".-:[]")) {
            return Err("the address must be like https://s3.eu-central-1.amazonaws.com, without the bucket");
        }
        if !word(&self.bucket, b".-_") {
            return Err("the bucket must be its name alone: letters, digits, dots and hyphens");
        }
        let part = |part: &str| word(part, b".-_") && part != "." && part != "..";
        if !self.folder.split('/').all(part) {
            return Err("the folder must be a name such as my-server: letters, digits, dots, hyphens, and / between names");
        }
        if !self.region.is_empty() && !word(&self.region, b"-") {
            return Err("the region must be like eu-central-1, or empty");
        }
        let plain = |text: &str| {
            !text.is_empty()
                && text.len() <= 512
                && text.bytes().all(|byte| byte.is_ascii_graphic())
        };
        if !plain(&self.key) || self.key.starts_with(['"', '\'']) {
            return Err("the access key cannot be right: it has a space, a quote or another character that no key has");
        }
        if !plain(&self.secret) || self.secret.starts_with(['"', '\'']) {
            return Err("the secret key cannot be right: it has a space, a quote or another character that no key has");
        }
        let passphrase = &self.passphrase;
        if passphrase.chars().count() < copies::SHORTEST || passphrase.len() > 1024 {
            return Err("the passphrase needs at least 12 characters");
        }
        if passphrase.trim() != passphrase
            || passphrase.starts_with(['"', '\''])
            || passphrase.chars().any(char::is_control)
        {
            return Err("the passphrase may not begin with a quote, nor begin or end with a space");
        }
        let mut text = format!(
            "RESTIC_REPOSITORY=s3:{address}/{}/{}\nRESTIC_PASSWORD={passphrase}\nAWS_ACCESS_KEY_ID={}\nAWS_SECRET_ACCESS_KEY={}\n",
            self.bucket, self.folder, self.key, self.secret
        );
        if !self.region.is_empty() {
            text.push_str("AWS_DEFAULT_REGION=");
            text.push_str(&self.region);
            text.push('\n');
        }
        Ok(text)
    }
}

/// A storage that answered and opens, and is not kept yet. Its file goes away with this.
pub(crate) struct Tried {
    file: PathBuf,
    _lock: copies::CopyLock,
    /// Whether a new repository was made in it.
    pub(crate) new: bool,
}

/// Tries a storage: looks whether it can be used, and makes the repository when there is none.
///
/// # Errors
/// Why it cannot be used.
pub(crate) fn try_out(own: &Stack, machine: &dyn Machine, text: &str) -> Result<Tried, CopyError> {
    let lock = copies::hold(own)?;
    let file = history::folder(own).join(TRIED);
    let wrong = |error: std::io::Error| CopyError::Storage {
        path: file.clone(),
        reason: error.to_string(),
    };
    // A program that was killed may have left one; the lock is held.
    match std::fs::remove_file(&file) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(wrong(error)),
        _ => {}
    }
    machine.create_private(&file, text).map_err(wrong)?;
    let mut tried = Tried {
        file,
        _lock: lock,
        new: false,
    };
    let target = target(tried.file.clone(), own.folder.clone());
    tried.new = Storage::new(machine, target)?.prepare()?;
    Ok(tried)
}

impl Tried {
    /// From now on the panel sends its copies there.
    ///
    /// # Errors
    /// When the file cannot be written.
    pub(crate) fn keep(self, own: &Stack, machine: &dyn Machine) -> Result<bool, CopyError> {
        copies::keep(machine, &self.file, &copies::choice_file(own))?;
        Ok(self.new)
    }
}

impl Drop for Tried {
    fn drop(&mut self) {
        // It holds keys, and is private. The next try removes one that stays.
        drop(std::fs::remove_file(&self.file));
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;
    use crate::copies::tests::{Host, STORAGE as FILE};
    use crate::history::Event;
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
    fn another_storage_gets_its_first_copy_at_once_and_the_same_one_does_not() {
        let world = World::new("other");
        let (own, host) = (&world.own, &world.host);
        world.init().unwrap();
        send(own, host, None).unwrap();
        world.init().unwrap();
        assert!(!due(own, host) && standing(own, host).unwrap().sent.is_some());
        host.clock.set(500);
        host.set.set(400);
        assert!(due(own, host));
        let now = standing(own, host).unwrap();
        assert_eq!((now.sent, now.sending, now.problem), (None, false, None));
    }

    type Change = fn(&mut Given);

    fn given(change: impl FnOnce(&mut Given)) -> Result<String, &'static str> {
        let mut given = Given {
            address: "https://s3.example.com/".to_owned(),
            bucket: "copies".to_owned(),
            folder: "my-server".to_owned(),
            region: "eu-central-1".to_owned(),
            key: "server".to_owned(),
            secret: "server/secret+1=".to_owned(),
            passphrase: "words of a passphrase".to_owned(),
        };
        change(&mut given);
        given.file()
    }

    #[test]
    fn what_a_person_gives_makes_a_file_that_restic_reads_or_is_refused_without_being_said_back() {
        let text = given(|_| ()).unwrap();
        assert!(text.starts_with("RESTIC_REPOSITORY=s3:https://s3.example.com/copies/my-server\n"));
        assert!(text.ends_with("AWS_DEFAULT_REGION=eu-central-1\n"));
        assert!(!given(|one| one.region.clear()).unwrap().contains("REGION"));
        let wrong: [(&str, Change); 11] = [
            ("address", |one| one.address = "s3.example.com".to_owned()),
            ("address", |one| {
                one.address = "https://s3.example.com/x".to_owned();
            }),
            ("address", |one| {
                one.address = "https://a:b@s3.example.com".to_owned();
            }),
            ("bucket", |one| one.bucket = "a/b".to_owned()),
            ("folder", |one| one.folder = "../other".to_owned()),
            ("folder", |one| one.folder.clear()),
            ("region", |one| one.region = "a\nLD_PRELOAD=x".to_owned()),
            ("access key", |one| one.key = "a\nRESTIC_X=y".to_owned()),
            ("secret key", |one| one.secret = "a b".to_owned()),
            ("passphrase", |one| one.passphrase = "short".to_owned()),
            ("passphrase", |one| one.passphrase.push_str("\nRESTIC_X=y")),
        ];
        for (word, change) in wrong {
            let why = given(change).unwrap_err();
            assert!(why.contains(word), "{word}: {why}");
        }
    }

    #[test]
    fn a_storage_that_was_tried_is_kept_only_when_asked_to() {
        let world = World::new("tried");
        let (own, host) = (&world.own, &world.host);
        let file = history::folder(own).join(TRIED);
        host.looks.replace(vec!["12"]);
        assert!(try_out(own, host, FILE).is_err());
        assert!(!file.exists() && !set(own, host));
        host.looks.replace(vec!["0"]);
        let tried = try_out(own, host, FILE).unwrap();
        let rights = std::fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(rights & 0o777, 0o600);
        drop(tried);
        assert!(!file.exists() && !set(own, host));
        let tried = try_out(own, host, FILE).unwrap();
        assert!(!tried.keep(own, host).unwrap());
        assert!(!file.exists() && set(own, host));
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
