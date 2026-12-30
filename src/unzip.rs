//! Taking a zip file apart that somebody sent. Nothing of it gets a place outside the new folder, and it cannot
//! fill the disk.

use std::fs::{File, OpenOptions};
use std::io::{self, Read as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};

use thiserror::Error;
use zip::result::ZipError;
use zip::ZipArchive;

use crate::source::{DOCKERFILE, MOST};

/// More files than this is nearly always a folder of packages.
const MOST_FILES: usize = 100_000;
/// The longest path that a link may lead to.
const LONGEST_LINK: u64 = 4_096;
/// What a Mac adds to every zip file.
const OF_A_MAC: &str = "__MACOSX";

/// Why a zip file cannot be used.
#[derive(Debug, Error)]
pub enum UnzipError {
    /// It cannot be read.
    #[error("cannot read the zip file: {0}")]
    Zip(#[from] ZipError),
    /// A name leads out of the folder.
    #[error("the zip file is refused: `{0}` leads out of its folder")]
    Outside(String),
    /// Too many files.
    #[error("the zip file is refused: it holds more than {MOST_FILES} files")]
    TooMany,
    /// Too much.
    #[error("the zip file is refused: it holds more than {MOST} when it is taken apart")]
    TooLarge,
    /// A file cannot be written.
    #[error("cannot take the zip file apart at {path}: {source}")]
    File {
        /// The file.
        path: PathBuf,
        /// What went wrong.
        source: io::Error,
    },
}

fn at(path: &Path) -> impl FnOnce(io::Error) -> UnzipError + '_ {
    |source| UnzipError::File {
        path: path.to_owned(),
        source,
    }
}

/// Takes the file apart in `to`, an empty private folder, and gives the folder in it with the code: a zip file often
/// holds one folder with everything in it.
///
/// # Errors
/// Why it cannot be used. What was written until then stays.
pub fn open(zip: &Path, to: &Path) -> Result<PathBuf, UnzipError> {
    let mut archive = ZipArchive::new(File::open(zip).map_err(at(zip))?)?;
    if archive.len() > MOST_FILES {
        return Err(UnzipError::TooMany);
    }
    let mut left = MOST.0;
    let mut links = Vec::new();
    for number in 0..archive.len() {
        let mut entry = archive.by_index(number)?;
        let place = entry.enclosed_name().ok_or_else(|| {
            let name = entry.name().unwrap_or_default();
            UnzipError::Outside(name.into_owned())
        })?;
        if place.starts_with(OF_A_MAC) {
            continue;
        }
        let target = to.join(&place);
        if entry.is_dir() {
            std::fs::create_dir_all(&target).map_err(at(&target))?;
            continue;
        }
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(at(parent))?;
        }
        if entry.is_symlink() {
            let mut leads = String::new();
            (&mut entry)
                .take(LONGEST_LINK)
                .read_to_string(&mut leads)
                .map_err(at(&target))?;
            links.push((target, leads));
            continue;
        }
        let runs = entry.unix_mode().is_some_and(|mode| mode & 0o100 != 0);
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(if runs { 0o700 } else { 0o600 })
            .open(&target)
            .map_err(at(&target))?;
        // What the file says about its own size is not believed.
        let mut limited = (&mut entry).take(left.saturating_add(1));
        let bytes = io::copy(&mut limited, &mut file).map_err(at(&target))?;
        left = left.checked_sub(bytes).ok_or(UnzipError::TooLarge)?;
    }
    // Last, when every folder is there: until now no name could go through a link.
    for (target, leads) in links {
        std::os::unix::fs::symlink(leads, &target).map_err(at(&target))?;
    }
    Ok(code_in(to))
}

/// The folder itself, or the only one in it.
fn code_in(folder: &Path) -> PathBuf {
    if folder.join(DOCKERFILE).is_file() {
        return folder.to_owned();
    }
    let mut folders = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_name() != ".DS_Store");
    match (folders.next(), folders.next()) {
        (Some(only), None) if only.file_type().is_ok_and(|kind| kind.is_dir()) => only.path(),
        _ => folder.to_owned(),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::Write as _;
    use std::os::unix::fs::PermissionsExt as _;
    use zip::write::SimpleFileOptions;
    use zip::ZipWriter;

    /// A zip file with these files.
    pub(crate) fn zipped(files: &[(&str, &str)]) -> Vec<u8> {
        let mut zip = ZipWriter::new(io::Cursor::new(Vec::new()));
        for (name, text) in files {
            let options = SimpleFileOptions::default().unix_permissions(0o755);
            zip.start_file(*name, options).unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("orcargo-unzip-{}-{name}", std::process::id()));
            std::fs::create_dir_all(path.join("to")).unwrap();
            Self(path)
        }

        fn open(&self, bytes: &[u8]) -> Result<PathBuf, UnzipError> {
            let zip = self.0.join("code.zip");
            std::fs::write(&zip, bytes).unwrap();
            open(&zip, &self.0.join("to"))
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn the_folder_with_the_code_is_found() {
        let folder = Folder::new("found");
        let files = [
            ("blog-main/Dockerfile", "x"),
            ("__MACOSX/blog-main/._a", "x"),
        ];
        let code = folder.open(&zipped(&files)).unwrap();
        assert_eq!(code, folder.0.join("to/blog-main"));
        let mode = std::fs::metadata(code.join(DOCKERFILE))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o700, "it can be run");

        let folder = Folder::new("top");
        let code = folder
            .open(&zipped(&[("Dockerfile", "x"), ("web/a", "x")]))
            .unwrap();
        assert_eq!(code, folder.0.join("to"));
    }

    #[test]
    fn a_name_cannot_lead_out() {
        for name in ["../out", "a/../../out"] {
            let folder = Folder::new("out");
            let result = folder.open(&zipped(&[(name, "x")]));
            assert!(matches!(result, Err(UnzipError::Outside(_))), "{name}");
            assert!(!folder.0.join("out").exists());
        }
    }

    #[test]
    fn a_name_cannot_go_through_a_link() {
        let folder = Folder::new("link");
        let away = folder.0.join("away");
        std::fs::create_dir(&away).unwrap();
        let options = SimpleFileOptions::default();
        for second_is_link in [false, true] {
            let mut zip = ZipWriter::new(io::Cursor::new(Vec::new()));
            zip.add_symlink("a", away.to_str().unwrap(), options)
                .unwrap();
            if second_is_link {
                zip.add_symlink("a/file", "x", options).unwrap();
            } else {
                zip.start_file("a/file", options).unwrap();
            }
            let bytes = zip.finish().unwrap().into_inner();
            assert!(folder.open(&bytes).is_err());
            assert_eq!(std::fs::read_dir(&away).unwrap().count(), 0);
            std::fs::remove_dir_all(folder.0.join("to")).unwrap();
            std::fs::create_dir(folder.0.join("to")).unwrap();
        }
    }

    #[test]
    fn a_small_file_that_becomes_too_large_is_stopped() {
        let folder = Folder::new("large");
        let mut zip = ZipWriter::new(io::Cursor::new(Vec::new()));
        zip.start_file("zeros", SimpleFileOptions::default())
            .unwrap();
        let piece = vec![0; 10_000_000];
        for _ in 0..=MOST.0 / 10_000_000 {
            zip.write_all(&piece).unwrap();
        }
        let bytes = zip.finish().unwrap().into_inner();
        assert!(bytes.len() < 10_000_000);
        assert!(matches!(folder.open(&bytes), Err(UnzipError::TooLarge)));
    }

    #[test]
    fn what_is_no_zip_file_is_refused() {
        let folder = Folder::new("none");
        assert!(matches!(
            folder.open(b"PK and more"),
            Err(UnzipError::Zip(_))
        ));
    }
}
