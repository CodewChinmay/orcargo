//! A backup of the panel itself, as one sealed file: its database, the key of its stored secrets, what the
//! gateway leaves beside them, and the files of the apps that it made.
//!
//! The file opens with a passphrase only. The data of the apps is not in it: that is in volumes and in the
//! archives of each app. Zip files with code that wait in `uploads/`, and the code of a build that
//! runs, are left out: they are sent again.

use std::fs::{DirBuilder, File, OpenOptions};
use std::io::{ErrorKind, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Component, Path, PathBuf};

use data_encoding::BASE64;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::apps::FOLDER_PREFIX;
use crate::build;
use crate::gateway::file::FILE as GATEWAY;
use crate::panel_copies::STORAGE;
use crate::secret::{self, Place, SealError, Secret, Vault};
use crate::store::{self, Copy, Store, StoreError, Taken, VaultError, DATABASE};

/// The first line of every such file. The number changes when the file is made in another way.
const HEAD: &[u8] = b"orcargo panel backup 1\n";
const SEALED: Place = Place::new("panel backup", "files", 1);
/// The fewest characters of a passphrase.
pub const SHORTEST: usize = 12;
/// The folder of an app that holds the archives of its data.
const ARCHIVES: &str = "backups";

/// Why there is no backup, or why one was not put back.
#[derive(Debug, Error)]
pub enum Error {
    /// The data folder has no database.
    #[error("there is no panel in {0}; name its data folder with {variable}", variable = store::FOLDER_VARIABLE)]
    NoPanel(PathBuf),
    /// The passphrase can be guessed.
    #[error("the passphrase needs at least {SHORTEST} characters")]
    Short,
    /// The backup would go with what it is a backup of.
    #[error("{0} is inside the data folder of the panel; a backup belongs somewhere else")]
    Inside(PathBuf),
    /// A file or folder cannot be used.
    #[error("cannot use {path}: {source}")]
    File {
        /// The file or folder.
        path: PathBuf,
        /// What went wrong.
        source: std::io::Error,
    },
    /// The name of a file is not text.
    #[error("{0} has a name that is not text")]
    Name(PathBuf),
    /// The store or its key cannot be used.
    #[error(transparent)]
    Vault(#[from] VaultError),
    /// Sealing failed.
    #[error(transparent)]
    Seal(#[from] SealError),
    /// It is no backup of a panel.
    #[error("{0} is not a backup of a panel that this orcargo knows")]
    Other(PathBuf),
    /// The passphrase is another one.
    #[error("{0} does not open: the passphrase is another one, or the file was changed")]
    Closed(PathBuf),
    /// A panel is there already.
    #[error("there is a panel in {0} already, and nothing is written over it. Stop it, then move the folder away")]
    There(PathBuf),
    /// Something else is there.
    #[error("{0} is there already, and nothing is written over it")]
    InTheWay(PathBuf),
    /// The apps would not be found.
    #[error(
        "the panel was in {was}, and its apps are kept with that place. Put it back there: {variable}={was}, not {here}",
        variable = store::FOLDER_VARIABLE
    )]
    Elsewhere {
        /// The data folder that the backup was made of.
        was: String,
        /// The one that was asked for.
        here: PathBuf,
    },
}

impl From<StoreError> for Error {
    fn from(error: StoreError) -> Self {
        Self::Vault(error.into())
    }
}

fn at(path: &Path) -> impl FnOnce(std::io::Error) -> Error + '_ {
    move |source| Error::File {
        path: path.to_owned(),
        source,
    }
}

/// What is sealed in the file.
#[derive(Serialize, Deserialize)]
struct Packed {
    /// When it was made, in seconds since 1970.
    made: u64,
    /// The version of the program that made it.
    program: String,
    /// The data folder, with no link left in it. The list of stacks names the apps by it.
    folder: String,
    database: String,
    key: Option<String>,
    files: Vec<PackedFile>,
}

/// One file beside the database.
#[derive(Serialize, Deserialize)]
struct PackedFile {
    /// From the data folder.
    path: String,
    data: String,
}

/// What a backup holds, for a person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Contents {
    /// When it was made, in seconds since 1970.
    pub made: u64,
    /// The version of the program that made it.
    pub program: String,
    /// The data folder that it was made of.
    pub folder: String,
    /// How many people have an account.
    pub people: u32,
    /// How many apps have their files in it.
    pub apps: usize,
    /// The folders of the stacks in the list that the panel did not make. Nothing of them is in it.
    pub elsewhere: Vec<String>,
    /// Whether the stored secrets also need the passphrase of `ORCARGO_SECRET`, which is not in it.
    pub needs_secret: bool,
}

/// A backup that was made, and opened again to prove it.
#[derive(Debug)]
pub struct Made {
    /// The file.
    pub path: PathBuf,
    /// Its length.
    pub bytes: u64,
    /// What it holds.
    pub contents: Contents,
    /// Folders with archives of the data of apps, which are not in it.
    pub archives: Vec<PathBuf>,
}

/// A backup that opened, and whose database and key are good.
pub struct Backup {
    path: PathBuf,
    packed: Packed,
    copy: Copy,
    /// What it holds.
    pub contents: Contents,
}

impl std::fmt::Debug for Backup {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Backup")
            .field("path", &self.path)
            .field("contents", &self.contents)
            .finish_non_exhaustive()
    }
}

/// Makes a backup of the panel in `data`, as a new file in the folder `to`. The panel may run meanwhile. The
/// file is opened again before this answers.
///
/// # Errors
/// Why there is no backup; a file that was begun is removed.
pub fn make(data: &Path, to: &Path, passphrase: &Secret, now: u64) -> Result<Made, Error> {
    write(data, to, passphrase, now, false)
}

/// The same for a file that leaves the machine at once, so it may be in the data folder until then.
pub(crate) fn make_to_send(
    data: &Path,
    to: &Path,
    passphrase: &Secret,
    now: u64,
) -> Result<Made, Error> {
    write(data, to, passphrase, now, true)
}

fn write(
    data: &Path,
    to: &Path,
    passphrase: &Secret,
    now: u64,
    may_be_inside: bool,
) -> Result<Made, Error> {
    if String::from_utf8_lossy(passphrase.expose()).chars().count() < SHORTEST {
        return Err(Error::Short);
    }
    let mut store = Store::existing(data)?.ok_or_else(|| Error::NoPanel(data.to_owned()))?;
    let root = data.canonicalize().map_err(at(data))?;
    let to = to.canonicalize().map_err(at(to))?;
    if !may_be_inside && to.starts_with(&root) {
        return Err(Error::Inside(to));
    }
    // The list first: an app that is made meanwhile has files that no list names, and never the other way.
    let Taken { database, key } = store.take()?;
    drop(store);
    let mut found = Found::default();
    found.look(&root)?;
    let packed = Packed {
        made: now,
        program: env!("CARGO_PKG_VERSION").to_owned(),
        folder: root
            .to_str()
            .ok_or_else(|| Error::Name(root.clone()))?
            .to_owned(),
        database: BASE64.encode(&database),
        key: key.map(|key| BASE64.encode(&key)),
        files: found.files,
    };
    let path = to.join(format!("panel-{now}.orcargo"));
    let bytes = seal(&packed, passphrase, &path)?;
    write_new(&path, &bytes)?;
    let proven = open(&path, passphrase);
    let backup = proven.inspect_err(|_| drop(std::fs::remove_file(&path)))?;
    Ok(Made {
        bytes: bytes.len() as u64,
        contents: backup.contents,
        archives: found.archives,
        path,
    })
}

fn seal(packed: &Packed, passphrase: &Secret, path: &Path) -> Result<Vec<u8>, Error> {
    let text = serde_json::to_vec(packed).map_err(|error| at(path)(error.into()))?;
    let salt: [u8; secret::SALT] = secret::random()?;
    let vault = Vault::derive_for_file(passphrase, &salt)?;
    let sealed = vault.seal(SEALED, &Secret::from(text))?;
    Ok([HEAD, &salt, &sealed].concat())
}

/// Opens a backup and looks whether its database and its key are good. Nothing is written.
///
/// # Errors
/// Why it cannot be used.
pub fn open(path: &Path, passphrase: &Secret) -> Result<Backup, Error> {
    let bytes = std::fs::read(path).map_err(at(path))?;
    let other = || Error::Other(path.to_owned());
    let (salt, sealed) = bytes
        .strip_prefix(HEAD)
        .and_then(|rest| rest.split_first_chunk::<{ secret::SALT }>())
        .ok_or_else(other)?;
    let text = Vault::derive_for_file(passphrase, salt)?
        .open(SEALED, sealed)
        .map_err(|_| Error::Closed(path.to_owned()))?;
    let packed: Packed = serde_json::from_slice(text.expose()).map_err(|_| other())?;
    let bytes_of = |text: &str| BASE64.decode(text.as_bytes()).map_err(|_| other());
    let key = packed.key.as_deref().map(bytes_of).transpose()?;
    let copy = Copy::of(&bytes_of(&packed.database)?, key.as_deref(), path)?;
    if !packed.files.iter().all(|file| belongs(&file.path)) {
        return Err(other());
    }
    let contents = Contents {
        made: packed.made,
        program: packed.program.clone(),
        folder: packed.folder.clone(),
        people: copy.people,
        apps: copy.stacks.iter().filter(|stack| stack.managed).count(),
        elsewhere: copy
            .stacks
            .iter()
            .filter(|stack| !stack.managed)
            .map(|stack| stack.folder.clone())
            .collect(),
        needs_secret: copy.passphrase,
    };
    Ok(Backup {
        path: path.to_owned(),
        packed,
        copy,
        contents,
    })
}

/// Whether a path is one that a backup takes, and leads nowhere else.
fn belongs(path: &str) -> bool {
    let plain = Path::new(path)
        .components()
        .all(|part| matches!(part, Component::Normal(_)));
    let app = path.split_once('/').is_some_and(|(folder, _)| {
        folder.starts_with(FOLDER_PREFIX) && folder.len() > FOLDER_PREFIX.len()
    });
    plain && (app || path == GATEWAY || path == STORAGE)
}

impl Backup {
    /// Puts the panel back in `data`, where none may be. Everybody is signed out. Nothing is written over, and
    /// when this fails, what it wrote is removed again.
    ///
    /// # Errors
    /// Why nothing was put back.
    pub fn put_back(self, data: &Path) -> Result<Contents, Error> {
        if data.join(DATABASE).exists() {
            return Err(Error::There(data.to_owned()));
        }
        let mut written = Written::default();
        let made_folder = !data.exists();
        Store::make_folder(data)?;
        if made_folder {
            written.folders.push(data.to_owned());
        }
        let root = data.canonicalize().map_err(at(data))?;
        if self.contents.apps > 0 && root != Path::new(&self.packed.folder) {
            return Err(Error::Elsewhere {
                was: self.packed.folder,
                here: root,
            });
        }
        // A log of another database would be taken for one of this.
        for name in store::BESIDE {
            if root.join(name).exists() {
                return Err(Error::InTheWay(root.join(name)));
            }
        }
        let other = || Error::Other(self.path.clone());
        let bytes_of = |text: &str| BASE64.decode(text.as_bytes()).map_err(|_| other());
        for file in &self.packed.files {
            written.file(&root, Path::new(&file.path), &bytes_of(&file.data)?)?;
        }
        if let Some(key) = &self.packed.key {
            written.file(&root, Path::new(store::KEY_FILE), &bytes_of(key)?)?;
        }
        let database = self.copy.signed_out(&self.path)?;
        // Last, as this is what makes the folder a panel.
        written.file(&root, Path::new(DATABASE), &database)?;
        written.done = true;
        Ok(self.contents)
    }
}

/// What a restore wrote. It is removed again unless the restore is done.
#[derive(Default)]
struct Written {
    folders: Vec<PathBuf>,
    files: Vec<PathBuf>,
    done: bool,
}

impl Written {
    fn file(&mut self, root: &Path, path: &Path, bytes: &[u8]) -> Result<(), Error> {
        let mut folder = root.to_owned();
        for part in path.parent().into_iter().flat_map(Path::components) {
            folder.push(part);
            if self.folders.contains(&folder) {
                continue;
            }
            match DirBuilder::new().mode(0o700).create(&folder) {
                Ok(()) => self.folders.push(folder.clone()),
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                    return Err(Error::InTheWay(folder));
                }
                Err(error) => return Err(at(&folder)(error)),
            }
        }
        let path = root.join(path);
        write_new(&path, bytes)?;
        self.files.push(path);
        Ok(())
    }
}

impl Drop for Written {
    fn drop(&mut self) {
        if self.done {
            return;
        }
        // Only what this restore made, and a folder only while it is empty. What cannot be removed stays, and
        // the next try names it.
        for file in &self.files {
            drop(std::fs::remove_file(file));
        }
        for folder in self.folders.iter().rev() {
            drop(std::fs::remove_dir(folder));
        }
    }
}

/// Writes a new file for its owner only, and waits until it is on the disk. A file that could not be written
/// whole is removed.
fn write_new(path: &Path, bytes: &[u8]) -> Result<(), Error> {
    let mut file = match OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::AlreadyExists => {
            return Err(Error::InTheWay(path.to_owned()));
        }
        Err(error) => return Err(at(path)(error)),
    };
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    let written = written.and_then(|()| match path.parent() {
        Some(folder) => File::open(folder)?.sync_all(),
        None => Ok(()),
    });
    written.map_err(|error| {
        drop(std::fs::remove_file(path));
        at(path)(error)
    })
}

/// The files beside the database that a backup takes.
#[derive(Default)]
struct Found {
    files: Vec<PackedFile>,
    archives: Vec<PathBuf>,
}

impl Found {
    fn look(&mut self, root: &Path) -> Result<(), Error> {
        self.take(root, &root.join(STORAGE))?;
        for (name, path) in entries(root)? {
            if name == GATEWAY {
                self.take(root, &path)?;
            } else if name.starts_with(FOLDER_PREFIX) && path.is_dir() && !path.is_symlink() {
                self.app(root, &path, true)?;
            }
        }
        Ok(())
    }

    /// Every file of an app but the archives of its data, the code of a build, and files that only
    /// say who works now.
    fn app(&mut self, root: &Path, folder: &Path, top: bool) -> Result<(), Error> {
        for (name, path) in entries(folder)? {
            if build::is_work(&path) {
                continue;
            }
            let kind = match std::fs::symlink_metadata(&path) {
                Ok(metadata) => metadata.file_type(),
                // The panel may run, and removes a file of a finished job.
                Err(error) if error.kind() == ErrorKind::NotFound => continue,
                Err(error) => return Err(at(&path)(error)),
            };
            if kind.is_dir() && top && name == ARCHIVES {
                if !entries(&path)?.is_empty() {
                    self.archives.push(path);
                }
            } else if kind.is_dir() {
                self.app(root, &path, false)?;
            } else if kind.is_file()
                && name != "lock"
                && path.extension().is_none_or(|end| end != "lock")
            {
                self.take(root, &path)?;
            }
        }
        Ok(())
    }

    fn take(&mut self, root: &Path, path: &Path) -> Result<(), Error> {
        let bytes = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(at(path)(error)),
        };
        let inside = path
            .strip_prefix(root)
            .ok()
            .and_then(Path::to_str)
            .ok_or_else(|| Error::Name(path.to_owned()))?;
        self.files.push(PackedFile {
            path: inside.to_owned(),
            data: BASE64.encode(&bytes),
        });
        Ok(())
    }
}

/// What is in a folder, in the order of the names.
fn entries(folder: &Path) -> Result<Vec<(String, PathBuf)>, Error> {
    let mut all = Vec::new();
    for entry in std::fs::read_dir(folder).map_err(at(folder))? {
        let path = entry.map_err(at(folder))?.path();
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| Error::Name(path.clone()))?
            .to_owned();
        all.push((name, path));
    }
    all.sort();
    Ok(all)
}
