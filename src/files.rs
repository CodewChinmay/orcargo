//! The files of a release on a server: they arrive in a folder of their own, take their places in one go
//! under the lock of a change, and the files they replace are kept for going back.
//!
//! Until the history says that a change began, the switch can be undone, and [`recover`] does that also
//! after a crash. From then on the history names the kept files, so going back finds them.
//!
//! These are real files of real folders, like the locks, so nothing here goes through the `Machine`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions, Permissions};
use std::io::{self, ErrorKind, Write as _};
use std::os::unix::fs::{symlink, OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::config::{self, ConfigError, Stack};
use crate::history::{self, DeploymentId, History};

/// Where Orcargo keeps its own files; a release may not bring any.
const OWN: &str = ".orcargo";
/// What was sent and never used is removed after this time: until then it may still be arriving.
const FORGOTTEN: Duration = Duration::from_hours(24);

/// Why the files of a release cannot take their places, or the earlier ones cannot come back.
#[derive(Debug, Error)]
pub enum FilesError {
    /// A file cannot be used.
    #[error("cannot use {path}: {reason}")]
    File {
        /// The file.
        path: PathBuf,
        /// What went wrong. It is in the message, so it is not named as the source too.
        reason: io::Error,
    },
    /// The release holds something that cannot be put in its place.
    #[error("the release cannot be used: {0}")]
    Release(String),
}

fn at(path: &Path) -> impl FnOnce(io::Error) -> FilesError + '_ {
    move |reason| FilesError::File {
        path: path.to_owned(),
        reason,
    }
}

/// What stood at a path before a release came.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Before {
    /// A file, which is kept.
    File,
    /// Nothing, so going back removes what the release brought.
    Nothing,
}

/// What going back needs: every path that the releases since then touched, and the files that the
/// version before had been sent with.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Kept {
    sent: BTreeSet<String>,
    paths: BTreeMap<String, Before>,
}

/// A switch that the history does not know yet.
#[derive(Debug, Serialize, Deserialize)]
struct Switch {
    files: DeploymentId,
    /// What undoes this switch alone: after a change that did not finish, that is less than going back.
    undo: String,
    /// The env file came along, as the server had none.
    env_file: Option<PathBuf>,
    /// How many changes the history knew. With more of them, something else began in between.
    changes: usize,
}

/// What [`recover`] found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recovered {
    /// No switch was open.
    Nothing,
    /// This change or a later one had begun, so the files stay as they are.
    Settled,
    /// No change had begun, so the files from before are back.
    Undone,
}

/// The folder of a stack, and that of one environment for Orcargo's own files.
#[derive(Debug, Clone)]
struct Place {
    folder: PathBuf,
    state: PathBuf,
}

impl Place {
    fn of(stack: &Stack) -> Self {
        Self {
            folder: stack.folder.clone(),
            state: history::folder(stack),
        }
    }

    fn marker(&self) -> PathBuf {
        self.state.join("switch.json")
    }

    /// The names of the files that the release which is in place was sent with.
    fn sent(&self) -> PathBuf {
        self.state.join("sent.json")
    }

    fn kept(&self, id: &DeploymentId) -> PathBuf {
        self.state.join("kept").join(id.as_str())
    }

    fn history(&self) -> Result<History, FilesError> {
        let path = self.state.join("history.jsonl");
        match fs::read_to_string(&path) {
            Ok(text) => Ok(History::parse(&text)),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(History::default()),
            Err(error) => Err(at(&path)(error)),
        }
    }

    fn deploys(&self) -> PathBuf {
        self.state.join("deploy")
    }
}

/// A release that was sent to this server and waits in a folder of its own.
#[derive(Debug)]
pub struct Incoming {
    id: DeploymentId,
    environment: String,
    place: Place,
}

/// Every file and link below a folder, by its path from there.
fn files_below(top: &Path) -> Result<BTreeSet<String>, FilesError> {
    let mut found = BTreeSet::new();
    let mut folders = vec![top.to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(&folder).map_err(at(&folder))? {
            let path = entry.map_err(at(&folder))?.path();
            let kind = fs::symlink_metadata(&path).map_err(at(&path))?.file_type();
            if kind.is_dir() {
                folders.push(path);
                continue;
            }
            let name = path
                .strip_prefix(top)
                .ok()
                .and_then(Path::to_str)
                .filter(|_| kind.is_file() || kind.is_symlink())
                .ok_or_else(|| {
                    FilesError::Release(format!("{} has no usable name", path.display()))
                })?;
            found.insert(name.to_owned());
        }
    }
    Ok(found)
}

/// A path without `./`, when it stays inside the folder it starts from.
fn inside(path: &Path) -> Option<String> {
    let mut plain = PathBuf::new();
    for part in path.components() {
        match part {
            Component::Normal(part) => plain.push(part),
            Component::CurDir => {}
            _ => return None,
        }
    }
    plain
        .to_str()
        .filter(|path| !path.is_empty())
        .map(str::to_owned)
}

/// Whether something other than a folder is there. A link to a folder counts as a folder only where
/// files are looked for below it.
fn is_there(path: &Path) -> Result<bool, FilesError> {
    match fs::symlink_metadata(path) {
        Ok(found) => Ok(!found.is_dir()),
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            Ok(false)
        }
        Err(error) => Err(at(path)(error)),
    }
}

/// Whether one of the folders on the way to a path is, for now, a file or a link that is listed too. What the
/// path leads to then belongs to somebody else: it is neither read nor removed through that link.
fn hidden(top: &Path, path: &str, listed: impl Fn(&str) -> bool) -> Result<bool, FilesError> {
    for above in Path::new(path).ancestors().skip(1) {
        if above.to_str().is_some_and(&listed) && is_there(&top.join(above))? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether two files are the same, so that one which a container uses is not replaced for nothing.
fn same(one: &Path, other: &Path) -> io::Result<bool> {
    let (first, second) = match (fs::symlink_metadata(one), fs::symlink_metadata(other)) {
        (Ok(first), Ok(second)) => (first, second),
        // A file can stand where the path of the other one has a folder.
        (Err(error), _) | (_, Err(error))
            if !matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) =>
        {
            return Err(error)
        }
        _ => return Ok(false),
    };
    if first.is_symlink() && second.is_symlink() {
        return Ok(fs::read_link(one)? == fs::read_link(other)?);
    }
    Ok(first.is_file()
        && second.is_file()
        && first.len() == second.len()
        && first.permissions().mode() == second.permissions().mode()
        && fs::read(one)? == fs::read(other)?)
}

/// Writes a copy with the same rights to a path where nothing is, and waits until the disk has it.
fn copy(from: &Path, to: &Path) -> io::Result<()> {
    if let Some(parent) = to.parent() {
        fs::create_dir_all(parent)?;
    }
    if fs::symlink_metadata(from)?.is_symlink() {
        return symlink(fs::read_link(from)?, to);
    }
    fs::copy(from, to)?;
    File::open(to)?.sync_all()
}

fn remove(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            Ok(())
        }
        result => result,
    }
}

/// Removes a folder that holds nothing but empty folders.
fn remove_empty(folder: &Path) -> io::Result<()> {
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            remove_empty(&entry.path())?;
        }
    }
    fs::remove_dir(folder)
}

/// Copies a file beside its place and moves it there, so that nobody ever reads half a file.
fn put(from: &Path, to: &Path) -> io::Result<()> {
    if same(from, to)? {
        return Ok(());
    }
    if fs::symlink_metadata(to).is_ok_and(|found| found.is_dir()) {
        remove_empty(to)?;
    }
    let name = to.file_name().unwrap_or_default().to_string_lossy();
    let beside = to.with_file_name(format!(".{name}.orcargo-new"));
    remove(&beside)?;
    copy(from, &beside)?;
    fs::rename(&beside, to)
}

/// Writes a file of Orcargo's own as a whole, and waits until the disk has it.
fn save(path: &Path, value: &impl Serialize) -> Result<(), FilesError> {
    let new = path.with_extension("new");
    let write = || {
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&new)?;
        file.write_all(serde_json::to_string(value)?.as_bytes())?;
        file.sync_all()?;
        fs::rename(&new, path)
    };
    write().map_err(at(path))
}

/// Reads a file of Orcargo's own; nothing when it is not there.
fn read<T: DeserializeOwned>(path: &Path) -> Result<Option<T>, FilesError> {
    match fs::read_to_string(path) {
        Ok(text) => serde_json::from_str(&text)
            .map(Some)
            .map_err(|error| at(path)(error.into())),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(at(path)(error)),
    }
}

fn remove_folder(path: &Path) -> Result<(), FilesError> {
    match fs::remove_dir_all(path) {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(at(path)(error)),
        _ => Ok(()),
    }
}

/// The folders below one, or none when it is not there.
fn folders_of(path: &Path) -> Result<Vec<PathBuf>, FilesError> {
    let entries = match fs::read_dir(path) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(at(path)(error)),
    };
    let mut found = Vec::new();
    for entry in entries {
        let entry = entry.map_err(at(path))?;
        if entry.file_type().map_err(at(path))?.is_dir() {
            found.push(entry.path());
        }
    }
    Ok(found)
}

impl Kept {
    /// Keeps what is at these paths now in a new folder. With `unfinished`, everything in that folder is
    /// kept as well and comes first: it is from before the first of several releases.
    fn write(
        place: &Place,
        folder: &Path,
        unfinished: Option<&Path>,
        sent: &BTreeSet<String>,
        paths: &BTreeSet<&str>,
    ) -> Result<(), FilesError> {
        let copies = folder.join("files");
        remove_folder(folder)?;
        fs::create_dir_all(&copies).map_err(at(&copies))?;
        fs::set_permissions(folder, Permissions::from_mode(0o700)).map_err(at(folder))?;
        let mut kept = match unfinished {
            Some(earlier) => {
                let earlier_copies = earlier.join("files");
                for path in files_below(&earlier_copies)? {
                    let from = earlier_copies.join(&path);
                    copy(&from, &copies.join(&path)).map_err(at(&from))?;
                }
                Self::read(earlier)?
            }
            None => Self {
                sent: sent.clone(),
                paths: BTreeMap::new(),
            },
        };
        for path in paths {
            if kept.paths.contains_key(*path) {
                continue;
            }
            let live = place.folder.join(path);
            let hidden = hidden(&place.folder, path, |above| paths.contains(above))?;
            let before = if !hidden && is_there(&live)? {
                copy(&live, &copies.join(path)).map_err(at(&live))?;
                Before::File
            } else {
                Before::Nothing
            };
            kept.paths.insert((*path).to_owned(), before);
        }
        save(&folder.join("list.json"), &kept)
    }

    fn read(folder: &Path) -> Result<Self, FilesError> {
        let path = folder.join("list.json");
        read(&path)?.ok_or_else(|| at(&path)(ErrorKind::NotFound.into()))
    }
}

impl Incoming {
    /// The release that was sent under this number to the stack in `folder`.
    #[must_use]
    pub fn new(folder: &Path, environment: &str, id: DeploymentId) -> Self {
        Self {
            id,
            environment: environment.to_owned(),
            place: Place {
                folder: folder.to_owned(),
                state: folder.join(OWN).join(environment),
            },
        }
    }

    /// Its number.
    #[must_use]
    pub fn id(&self) -> &DeploymentId {
        &self.id
    }

    fn arrived(&self) -> PathBuf {
        self.place.deploys().join(self.id.as_str())
    }

    /// The stack as it will be with this release. Nothing is changed to learn it, so a settings file
    /// that this program cannot read never gets into its place.
    ///
    /// # Errors
    /// When the release has no usable settings file.
    pub fn stack(&self) -> Result<Stack, ConfigError> {
        config::load_for(
            &self.arrived().join("files").join(config::FILE_NAME),
            &self.place.folder.join(config::FILE_NAME),
            Some(&self.environment),
        )
    }

    /// Says that this is the deployment that works now, for whoever wants to follow it, and removes what
    /// earlier ones left. Only under the lock of a change.
    ///
    /// # Errors
    /// When a file cannot be used.
    pub fn announce(&self) -> Result<(), FilesError> {
        announce_at(&self.place, &self.id)
    }

    /// Puts the files of the release into their places, and removes those that only the release before
    /// was sent with. What was there is kept. `unfinished` names the files that an unfinished change kept:
    /// going back means going back to those. Only under the lock of a change, and [`recover`] must follow.
    ///
    /// # Errors
    /// When a file cannot be used. Some files can be in their places then, until [`recover`].
    pub fn place(
        &self,
        stack: &Stack,
        unfinished: Option<&DeploymentId>,
    ) -> Result<(), FilesError> {
        let place = &self.place;
        let arrived = self.arrived().join("files");
        let mut new = files_below(&arrived)?;
        if new.iter().any(|path| Path::new(path).starts_with(OWN)) {
            return Err(FilesError::Release(format!(
                "it holds files in {OWN}, where Orcargo keeps its own"
            )));
        }
        let mut sent: BTreeSet<String> = read(&place.sent())?.unwrap_or_default();
        // An env file belongs to its server: it is brought once, and never replaced or removed.
        let env_file = stack.settings.env_file.as_deref();
        if let Some(name) = env_file.and_then(inside) {
            sent.remove(&name);
            if is_there(&place.folder.join(&name))? {
                new.remove(&name);
            }
        }

        let mut gone: BTreeSet<String> = sent.difference(&new).cloned().collect();
        let mut coming = Vec::new();
        for path in &new {
            let live = place.folder.join(path);
            // A file can stand where the release has a folder, and so can a link that an earlier one brought.
            for above in Path::new(path).ancestors().skip(1) {
                let there = place.folder.join(above);
                if let (false, true, Some(name)) =
                    (there.is_dir(), is_there(&there)?, above.to_str())
                {
                    gone.insert(name.to_owned());
                }
            }
            if hidden(&place.folder, path, |above| gone.contains(above))?
                || !same(&arrived.join(path), &live).map_err(at(&live))?
            {
                coming.push(path);
            }
        }
        let touched = gone.iter().chain(coming.iter().copied());
        let touched: BTreeSet<&str> = touched.map(String::as_str).collect();
        let folder = place.kept(&self.id);
        let undo = match unfinished {
            Some(earlier) => {
                Kept::write(place, &folder, Some(&place.kept(earlier)), &sent, &touched)?;
                format!("{}-undo", self.id.as_str())
            }
            None => self.id.as_str().to_owned(),
        };
        Kept::write(place, &folder.with_file_name(&undo), None, &sent, &touched)?;

        let settings = self.arrived().join("env");
        let settings = env_file
            .filter(|_| settings.exists())
            .map(|path| (settings, stack.path(path)))
            // Also a link that leads nowhere is the choice of the server.
            .filter(|(_, live)| fs::symlink_metadata(live).is_err());
        save(
            &place.marker(),
            &Switch {
                files: self.id.clone(),
                undo,
                env_file: settings.as_ref().map(|(_, live)| live.clone()),
                changes: place.history()?.attempts.len(),
            },
        )?;
        // Broken off from here on, both the old and the new files count as sent.
        save(&place.sent(), &sent.union(&new).collect::<BTreeSet<_>>())?;
        for path in &gone {
            let live = place.folder.join(path);
            // Docker makes a folder where a file that it should mount is missing; that one stays.
            if is_there(&live)? {
                remove(&live).map_err(at(&live))?;
            }
        }
        for path in coming {
            let live = place.folder.join(path);
            if let Some(parent) = live.parent() {
                fs::create_dir_all(parent).map_err(at(parent))?;
            }
            put(&arrived.join(path), &live).map_err(at(&live))?;
        }
        if let Some((from, live)) = settings {
            let bring = || {
                let mut file = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(&live)?;
                file.write_all(&fs::read(&from)?)?;
                file.sync_all()
            };
            bring().map_err(at(&live))?;
        }
        save(&place.sent(), &new)
    }

    /// Removes what arrived, once it was used or refused. The log of the deployment stays.
    ///
    /// # Errors
    /// When a file cannot be removed.
    pub fn discard(&self) -> Result<(), FilesError> {
        remove_folder(&self.arrived().join("files"))?;
        for name in ["env", "program"] {
            let path = self.arrived().join(name);
            remove(&path).map_err(at(&path))?;
        }
        Ok(())
    }
}

/// Whether the files that a change kept are still there.
///
/// # Errors
/// Why they cannot be used.
pub fn check(stack: &Stack, id: &DeploymentId) -> Result<(), FilesError> {
    let folder = Place::of(stack).kept(id);
    for (path, before) in Kept::read(&folder)?.paths {
        let copy = folder.join("files").join(path);
        if before == Before::File && !is_there(&copy)? {
            return Err(at(&copy)(ErrorKind::NotFound.into()));
        }
    }
    Ok(())
}

/// Puts back the files that a change kept. Doing it twice does no harm.
///
/// # Errors
/// When a file cannot be used.
pub fn put_back(stack: &Stack, id: &DeploymentId) -> Result<(), FilesError> {
    let place = Place::of(stack);
    put_back_from(&place, &place.kept(id))
}

fn put_back_from(place: &Place, folder: &Path) -> Result<(), FilesError> {
    let kept = Kept::read(folder)?;
    let copies = folder.join("files");
    let (files, nothing): (Vec<_>, Vec<_>) = kept
        .paths
        .iter()
        .partition(|(_, before)| **before == Before::File);
    // First what goes away: a folder can be in the place of a file.
    for (path, _) in nothing {
        let live = place.folder.join(path);
        // A link that is back already must not lead to a file of somebody else.
        let back = |above: &str| kept.paths.get(above) == Some(&Before::File);
        if !hidden(&place.folder, path, back)? && is_there(&live)? {
            remove(&live).map_err(at(&live))?;
        }
    }
    for (path, _) in files {
        let live = place.folder.join(path);
        if let Some(parent) = live.parent() {
            fs::create_dir_all(parent).map_err(at(parent))?;
        }
        put(&copies.join(path), &live).map_err(at(&live))?;
    }
    save(&place.sent(), &kept.sent)
}

/// Ends a switch that is open: the new files stay when the history says that their change began, and
/// otherwise those from before come back. Only under the lock of a change.
///
/// # Errors
/// When a file cannot be used. The switch stays open then, and can be ended later.
pub fn recover(stack: &Stack) -> Result<Recovered, FilesError> {
    let place = Place::of(stack);
    let Some(switch) = read::<Switch>(&place.marker())? else {
        return Ok(Recovered::Nothing);
    };
    let attempts = place.history()?.attempts;
    if attempts
        .iter()
        .any(|attempt| attempt.files.as_ref() == Some(&switch.files))
    {
        settle_at(&place, &switch.files)?;
        return Ok(Recovered::Settled);
    }
    if attempts.len() > switch.changes {
        // An older Orcargo does not know of the switch and changed the stack with the files as they were.
        // Taking files back now would pull them from under the version that runs.
        let marker = place.marker();
        remove(&marker).map_err(at(&marker))?;
        return Ok(Recovered::Settled);
    }
    let kept = place.kept(&switch.files);
    let undo = kept.with_file_name(&switch.undo);
    put_back_from(&place, &undo)?;
    if let Some(live) = switch.env_file {
        remove(&live).map_err(at(&live))?;
    }
    let marker = place.marker();
    remove(&marker).map_err(at(&marker))?;
    remove_folder(&kept)?;
    remove_folder(&undo)?;
    Ok(Recovered::Undone)
}

/// The change with these files began: they stay, the program that came along gets its place, and files that
/// only earlier changes needed for going back are removed.
///
/// # Errors
/// When a file cannot be used.
pub fn settle(stack: &Stack, id: &DeploymentId) -> Result<(), FilesError> {
    settle_at(&Place::of(stack), id)
}

/// The same as [`Incoming::announce`], for a deployment that brought no files.
///
/// # Errors
/// When a file cannot be used.
pub fn announce(stack: &Stack, id: &DeploymentId) -> Result<(), FilesError> {
    announce_at(&Place::of(stack), id)
}

fn announce_at(place: &Place, id: &DeploymentId) -> Result<(), FilesError> {
    let latest = place.deploys().join("latest");
    let earlier = match fs::read_to_string(&latest) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => String::new(),
        Err(error) => return Err(at(&latest)(error)),
    };
    fs::write(&latest, id.as_str()).map_err(at(&latest))?;
    for folder in folders_of(&place.deploys())? {
        if folder == place.deploys().join(id.as_str()) {
            continue;
        }
        let changed = fs::metadata(&folder).and_then(|found| found.modified());
        let age = SystemTime::now().duration_since(changed.map_err(at(&folder))?);
        let name = folder.file_name().and_then(|name| name.to_str());
        if name == Some(earlier.trim()) || age.is_ok_and(|age| age > FORGOTTEN) {
            remove_folder(&folder)?;
        }
    }
    Ok(())
}

fn settle_at(place: &Place, id: &DeploymentId) -> Result<(), FilesError> {
    let program = place.deploys().join(id.as_str()).join("program");
    if program.exists() {
        let live = place.folder.join(OWN).join("orcargo");
        // A move works also while the program runs.
        fs::rename(&program, &live).map_err(at(&live))?;
    }
    let marker = place.marker();
    remove(&marker).map_err(at(&marker))?;
    for folder in folders_of(&place.state.join("kept"))? {
        if folder != place.kept(id) {
            remove_folder(&folder)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
