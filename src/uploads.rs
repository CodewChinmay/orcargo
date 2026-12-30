//! The zip files that owners send to the panel for a build. Each stands in a private folder under the data folder
//! until it is used, and one person has at most one there.

use std::fs::{DirBuilder, File, OpenOptions};
use std::io::{self, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};

use axum::body::Bytes;
use thiserror::Error;

use crate::secret::SealError;
use crate::units;

/// The most that one file may hold. The code of an app is far smaller; its data does not belong in it.
pub(crate) const MOST: usize = 200_000_000;
/// Where they stand, in the data folder. Everything in it may be lost, so no backup holds it.
const FOLDER: &str = "uploads";
/// How every zip file begins, also an empty one.
const MARK: &[u8] = b"PK";

/// A part of a file that arrives.
pub(crate) enum Piece {
    /// More of it.
    More(Bytes),
    /// It is whole. Without this it broke off.
    End,
}

/// Why a file was not kept.
#[derive(Debug, Error)]
pub(crate) enum UploadError {
    #[error("the file did not arrive whole; send it again")]
    BrokeOff,
    #[error("a zip file for a build may hold at most {}; leave out what the build does not need", units::Bytes(MOST as u64))]
    TooLarge,
    #[error("this is not a zip file")]
    NotZip,
    #[error("the file is not here any more; send it again")]
    Gone,
    #[error("the file cannot be kept: {0}")]
    File(#[from] io::Error),
    #[error(transparent)]
    Random(#[from] SealError),
}

/// A file that goes away with this, unless it was kept.
struct Unfinished(PathBuf);

impl Drop for Unfinished {
    fn drop(&mut self) {
        // It is gone already when it was kept. The start of the panel removes what stays.
        drop(std::fs::remove_file(&self.0));
    }
}

fn name(person: i64, id: &str) -> String {
    format!("{person}-{id}.zip")
}

/// Writes what arrives into a file of this person, and gives its id. It takes the place of an earlier one.
pub(crate) fn keep(
    data: &Path,
    person: i64,
    mut next: impl FnMut() -> Option<Piece>,
) -> Result<String, UploadError> {
    let folder = data.join(FOLDER);
    match DirBuilder::new().mode(0o700).create(&folder) {
        Err(error) if error.kind() != io::ErrorKind::AlreadyExists => return Err(error.into()),
        _ => {}
    }
    let id = data_encoding::HEXLOWER.encode(&crate::secret::random::<16>()?);
    let unfinished = Unfinished(folder.join(format!("{person}-{id}.part")));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&unfinished.0)?;
    let mut bytes = 0_usize;
    let mut start: Vec<u8> = Vec::new();
    loop {
        match next() {
            None => return Err(UploadError::BrokeOff),
            Some(Piece::End) => break,
            Some(Piece::More(piece)) => {
                bytes = bytes.saturating_add(piece.len());
                if bytes > MOST {
                    return Err(UploadError::TooLarge);
                }
                let missing = MARK.len().saturating_sub(start.len());
                start.extend(piece.iter().take(missing));
                file.write_all(&piece)?;
            }
        }
    }
    if start != MARK {
        return Err(UploadError::NotZip);
    }
    let kept = name(person, &id);
    std::fs::rename(&unfinished.0, folder.join(&kept))?;
    let theirs = format!("{person}-");
    for entry in std::fs::read_dir(&folder)? {
        let entry = entry?;
        let old = entry.file_name();
        if old != *kept && old.to_str().is_some_and(|old| old.starts_with(&theirs)) {
            std::fs::remove_file(entry.path())?;
        }
    }
    Ok(id)
}

fn place(data: &Path, person: i64, id: &str) -> Result<PathBuf, UploadError> {
    // Only what `keep` gave: nothing else may become a part of a path.
    let given = id.len() == 32 && id.bytes().all(|byte| byte.is_ascii_hexdigit());
    Some(data.join(FOLDER).join(name(person, id)))
        .filter(|path| given && path.is_file())
        .ok_or(UploadError::Gone)
}

/// Whether this person sent this file and it was not used yet.
pub(crate) fn check(data: &Path, person: i64, id: &str) -> Result<(), UploadError> {
    place(data, person, id).map(drop)
}

/// Gives the file to a build: it moves to `to`, where nothing may be.
pub(crate) fn claim(data: &Path, person: i64, id: &str, to: &Path) -> Result<(), UploadError> {
    let from = place(data, person, id)?;
    // Holds the name, so that two builds of the same second do not take each other's file.
    File::create_new(to)?;
    std::fs::rename(from, to).inspect_err(|_| {
        // Only the empty file from above. The error that is told is the first one.
        drop(std::fs::remove_file(to));
    })?;
    Ok(())
}

/// Removes what was never used, when the panel starts.
pub(crate) fn clear(data: &Path) -> io::Result<()> {
    match std::fs::remove_dir_all(data.join(FOLDER)) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Data(PathBuf);

    impl Data {
        fn new(name: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("orcargo-uploads-{}-{name}", std::process::id()));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn send(
            &self,
            person: i64,
            pieces: &[&'static [u8]],
            whole: bool,
        ) -> Result<String, UploadError> {
            let mut left: Vec<_> = pieces
                .iter()
                .map(|piece| Piece::More(Bytes::from_static(piece)))
                .chain(whole.then_some(Piece::End))
                .rev()
                .collect();
            keep(&self.0, person, || left.pop())
        }

        fn files(&self) -> usize {
            std::fs::read_dir(self.0.join(FOLDER)).unwrap().count()
        }
    }

    impl Drop for Data {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn a_file_is_used_once_and_by_who_sent_it() {
        let data = Data::new("once");
        let id = data.send(1, &[b"P", b"K12"], true).unwrap();
        let to = data.0.join("there.zip");
        assert!(matches!(
            claim(&data.0, 2, &id, &to),
            Err(UploadError::Gone)
        ));
        assert!(matches!(
            check(&data.0, 1, "../../panel"),
            Err(UploadError::Gone)
        ));
        claim(&data.0, 1, &id, &to).unwrap();
        assert_eq!(std::fs::read(&to).unwrap(), b"PK12");
        assert!(matches!(
            claim(&data.0, 1, &id, &to),
            Err(UploadError::Gone)
        ));
    }

    #[test]
    fn a_name_that_is_taken_keeps_both_files() {
        let data = Data::new("taken");
        let to = data.0.join("there.zip");
        std::fs::write(&to, "first").unwrap();
        let id = data.send(1, &[b"PK"], true).unwrap();
        assert!(matches!(
            claim(&data.0, 1, &id, &to),
            Err(UploadError::File(_))
        ));
        assert_eq!(std::fs::read(&to).unwrap(), b"first");
        check(&data.0, 1, &id).unwrap();
    }

    #[test]
    fn what_is_not_whole_or_no_zip_leaves_nothing() {
        let data = Data::new("nothing");
        assert!(matches!(
            data.send(1, &[b"PK"], false),
            Err(UploadError::BrokeOff)
        ));
        assert!(matches!(
            data.send(1, &[b"<html>"], true),
            Err(UploadError::NotZip)
        ));
        assert!(matches!(data.send(1, &[], true), Err(UploadError::NotZip)));
        assert_eq!(data.files(), 0);
    }

    #[test]
    fn a_new_file_takes_the_place_of_the_one_before() {
        let data = Data::new("place");
        let first = data.send(1, &[b"PK"], true).unwrap();
        let other = data.send(11, &[b"PK"], true).unwrap();
        let second = data.send(1, &[b"PK"], true).unwrap();
        assert!(check(&data.0, 1, &first).is_err());
        check(&data.0, 1, &second).unwrap();
        check(&data.0, 11, &other).unwrap();
        clear(&data.0).unwrap();
        clear(&data.0).unwrap();
        assert!(check(&data.0, 1, &second).is_err());
    }
}
