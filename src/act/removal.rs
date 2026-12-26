//! Removal of a managed app. One that has a backup command is backed up first, always. One that
//! has none is removed only when the owner said in the request that there is no backup. The
//! caller holds the stack change lock.

use std::path::PathBuf;

use thiserror::Error;

use crate::backup::{self, BackupError};
use crate::config::Stack;
use crate::history;
use crate::machine::Machine;
use crate::probe::{self, message_of};
use crate::update::Person;
use crate::{compose, settings::Settings};

#[derive(Debug, Error)]
pub(crate) enum Error {
    #[error("the app name no longer matches the removal request")]
    Name,
    #[error("the final backup could not be made: {0}")]
    Backup(#[from] BackupError),
    #[error("Docker could not remove the app: {0}")]
    Docker(String),
    #[error("cannot record app removal: {0}")]
    Record(std::io::Error),
    #[error("{0}")]
    Settings(String),
    /// The request asked to skip a backup that this app can make.
    #[error(
        "this app has a backup command, so its final backup is always made: ask again without `without_backup`"
    )]
    BackupExists,
    /// Nothing can back this app up, and the request did not say that this is known.
    #[error(
        "Orcargo has no backup of this app, as it has no backup command. Removing it loses what is inside its containers. To remove it all the same, confirm that there is no backup (`without_backup`)"
    )]
    NoBackup,
}

/// What comes before the containers go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Before {
    /// The backup command of the settings file, verified.
    Backup,
    /// Nothing: there is no backup command, and the owner said so.
    Nothing,
}

/// Decides from the settings file, never from the request alone, what comes before the removal.
/// A request cannot skip a backup that can be made, and cannot remove what has none without
/// saying that it knows.
pub(crate) fn before(stack: &Stack, without_backup: bool) -> Result<Before, Error> {
    match (backup::command(stack).is_some(), without_backup) {
        (true, false) => Ok(Before::Backup),
        (true, true) => Err(Error::BackupExists),
        (false, true) => Ok(Before::Nothing),
        (false, false) => Err(Error::NoBackup),
    }
}

/// What the file of a begun removal holds when no backup was made.
const NO_BACKUP: &str = "no backup";

fn pending(stack: &Stack) -> PathBuf {
    history::folder(stack).join("removal-started")
}

fn done(stack: &Stack) -> PathBuf {
    history::folder(stack).join("removed")
}

pub(crate) fn removal_started(stack: &Stack, machine: &dyn Machine) -> bool {
    machine.exists(&pending(stack))
}

pub(crate) fn removed(stack: &Stack, machine: &dyn Machine) -> bool {
    machine.exists(&done(stack))
}

pub(crate) fn remove(
    stack: &Stack,
    machine: &dyn Machine,
    person: &mut dyn Person,
    name: &str,
    without_backup: bool,
) -> Result<(), Error> {
    if stack.name != name {
        return Err(Error::Name);
    }
    // Decided here, under the lock: the settings file may differ from what the page believed.
    let before = before(stack, without_backup)?;
    if removed(stack, machine) {
        return Ok(());
    }
    let settings = probe::settings(stack, machine).map_err(Error::Settings)?;
    if !removal_started(stack, machine) {
        let _owned = owned(stack, machine, &settings)?;
        let made = match before {
            Before::Backup => {
                person.show("Making the final backup.");
                backup::under_lock(stack, machine, person.asker(), true)?.to_string()
            }
            Before::Nothing => {
                person.show(
                    "Orcargo has no backup of this app: it has no backup command, so none is made. What is inside its containers is lost.",
                );
                NO_BACKUP.to_owned()
            }
        };
        machine
            .create(&pending(stack), &made)
            .map_err(Error::Record)?;
    }
    let ids = owned(stack, machine, &settings)?;
    for id in &ids {
        compose::control(machine, "stop", id)
            .map_err(|error| Error::Docker(message_of(&settings, &error)))?;
    }
    for id in &ids {
        compose::control(machine, "rm", id)
            .map_err(|error| Error::Docker(message_of(&settings, &error)))?;
    }
    machine
        .create(&done(stack), &machine.now().to_string())
        .map_err(Error::Record)?;
    person.show(match before {
        Before::Backup => "Containers removed. The app files, backups and volumes are retained.",
        Before::Nothing => {
            "Containers removed without a backup. The app files and volumes are retained."
        }
    });
    Ok(())
}

fn owned(stack: &Stack, machine: &dyn Machine, settings: &Settings) -> Result<Vec<String>, Error> {
    compose::owned_container_ids(stack, machine)
        .map_err(|error| Error::Docker(message_of(settings, &error)))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "a panic here is the failure report")]

    use std::collections::BTreeMap;
    use std::path::Path;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Mutex;
    use std::time::Duration;

    use super::*;
    use crate::config;
    use crate::machine::{Output, RunError};

    const WITH_BACKUP: &str =
        "    backup: {max_age: 1d, last_backup_command: ./last.sh, command: ./backup.sh}\n";

    /// A machine with one app of two containers, which remembers what was done to it.
    #[derive(Default)]
    struct Host {
        folder: String,
        /// A container of another folder is in the same Compose project.
        shared: bool,
        backup_fails: AtomicBool,
        /// Docker removes nothing, as when the change is cut off before it.
        rm_fails: AtomicBool,
        did: Mutex<Vec<String>>,
        files: Mutex<BTreeMap<String, String>>,
        history: Mutex<String>,
    }

    impl Host {
        fn did(&self) -> Vec<String> {
            self.did.lock().unwrap().clone()
        }

        fn file(&self, name: &str) -> Option<String> {
            let files = self.files.lock().unwrap();
            let found = files.iter().find(|(path, _)| path.ends_with(name));
            found.map(|(_, text)| text.clone())
        }
    }

    impl Machine for Host {
        fn run(&self, program: &str, args: &[&str], _: Duration) -> Result<Output, RunError> {
            let line = format!("{program} {}", args.join(" "));
            let good = |stdout: String| {
                Ok(Output {
                    success: true,
                    stdout,
                    stderr: String::new(),
                })
            };
            if line.contains(" config ") {
                return good(r#"{"name":"site","services":{"app":{}}}"#.to_owned());
            }
            if line.contains("ps -a") {
                let other = if self.shared {
                    "/srv/other"
                } else {
                    &self.folder
                };
                let (first, second) = ("a".repeat(64), "b".repeat(64));
                return good(format!(
                    "\"{first}\"\t\"{}\"\n\"{second}\"\t\"{other}\"\n",
                    self.folder
                ));
            }
            if line == "sh -c ./last.sh" {
                return good("1800000000\n".to_owned());
            }
            self.did.lock().unwrap().push(line.clone());
            if line.starts_with("docker rm") && self.rm_fails.load(Ordering::Relaxed) {
                return Ok(Output {
                    stderr: "the daemon went away".to_owned(),
                    ..Output::default()
                });
            }
            good(String::new())
        }
        fn feed(&self, _: &str, _: &[&str], _: &str, _: Duration) -> Result<Output, RunError> {
            unreachable!("a removal sends nothing")
        }
        fn step(
            &self,
            line: &str,
            flags: &[(&str, &str)],
            _: &mut dyn FnMut(&str),
        ) -> Result<bool, RunError> {
            assert_eq!(flags, [("ORCARGO_FINAL_BACKUP", "1")]);
            self.did.lock().unwrap().push(line.to_owned());
            Ok(!self.backup_fails.load(Ordering::Relaxed))
        }
        fn read(&self, path: &Path) -> std::io::Result<String> {
            if path.ends_with(".env") {
                Ok(String::new())
            } else if path.ends_with("history.jsonl") {
                Ok(self.history.lock().unwrap().clone())
            } else {
                Err(std::io::ErrorKind::NotFound.into())
            }
        }
        fn replace(&self, _: &Path, _: &str) -> std::io::Result<()> {
            unreachable!("a removal replaces no file")
        }
        fn create(&self, path: &Path, text: &str) -> std::io::Result<()> {
            let path = path.to_str().unwrap().to_owned();
            self.files.lock().unwrap().insert(path, text.to_owned());
            Ok(())
        }
        fn list(&self, _: &Path) -> std::io::Result<Vec<String>> {
            unreachable!("a removal lists no folder")
        }
        fn append(&self, _: &Path, line: &str) -> std::io::Result<()> {
            self.history.lock().unwrap().push_str(line);
            Ok(())
        }
        fn has_variable(&self, _: &str) -> bool {
            false
        }
        fn locked(&self, _: &Path) -> bool {
            false
        }
        fn wait(&self, _: Duration) {}
        fn exists(&self, path: &Path) -> bool {
            let files = self.files.lock().unwrap();
            files.contains_key(path.to_str().unwrap())
        }
        fn port_in_use(&self, _: &str, _: u16) -> bool {
            false
        }
        fn now(&self) -> u64 {
            1_800_000_000
        }
    }

    #[derive(Default)]
    struct Told(Vec<String>);

    impl Person for Told {
        fn show(&mut self, line: &str) {
            self.0.push(line.to_owned());
        }
        fn agrees(&mut self, _: &str) -> bool {
            unreachable!("a removal asks nothing")
        }
    }

    fn app(test: &str, backup: &str) -> (Stack, Host) {
        let folder =
            std::env::temp_dir().join(format!("orcargo-removal-{}-{test}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join(config::FILE_NAME);
        let settings = format!(
            "version: 1\nname: site\nenvironments:\n  apps:\n    compose_file: compose.yaml\n    env_file: .env\n{backup}"
        );
        std::fs::write(&path, settings).unwrap();
        let stack = config::load(&path, None).unwrap();
        std::fs::remove_dir_all(&folder).unwrap();
        let host = Host {
            folder: stack.folder.to_str().unwrap().to_owned(),
            ..Host::default()
        };
        (stack, host)
    }

    /// What Docker is told when both containers of the app go, and nothing else.
    fn gone() -> Vec<String> {
        let (first, second) = ("a".repeat(64), "b".repeat(64));
        vec![
            format!("docker stop {first}"),
            format!("docker stop {second}"),
            format!("docker rm {first}"),
            format!("docker rm {second}"),
        ]
    }

    #[test]
    fn an_app_without_a_backup_command_is_refused_until_the_owner_says_there_is_none() {
        let (stack, host) = app("word", "");
        let mut told = Told::default();
        let refused = remove(&stack, &host, &mut told, "site", false).unwrap_err();
        assert!(matches!(refused, Error::NoBackup), "{refused}");
        assert!(refused.to_string().contains("without_backup"));
        // Refused before anything changed or was written.
        assert_eq!(host.did(), [""; 0]);
        assert!(!removal_started(&stack, &host) && host.history.lock().unwrap().is_empty());

        remove(&stack, &host, &mut told, "site", true).unwrap();
        assert_eq!(host.did(), gone());
        assert!(removed(&stack, &host));
        assert_eq!(host.file("removal-started").as_deref(), Some("no backup"));
        // No backup is claimed anywhere: not in what is shown, not in the history.
        assert!(told.0.concat().contains("no backup of this app"));
        assert!(told.0.concat().contains("removed without a backup"));
        assert!(host.history.lock().unwrap().is_empty());
    }

    #[test]
    fn an_app_with_a_backup_command_is_backed_up_whatever_the_request_says() {
        let (stack, host) = app("skip", WITH_BACKUP);
        let mut told = Told::default();
        let refused = remove(&stack, &host, &mut told, "site", true).unwrap_err();
        assert!(matches!(refused, Error::BackupExists), "{refused}");
        assert_eq!(host.did(), [""; 0]);
        assert!(!removal_started(&stack, &host));

        // A backup that fails leaves the containers, and the word does not help afterwards.
        host.backup_fails.store(true, Ordering::Relaxed);
        let failed = remove(&stack, &host, &mut told, "site", false).unwrap_err();
        assert!(matches!(failed, Error::Backup(_)), "{failed}");
        assert_eq!(host.did(), ["./backup.sh"]);
        assert!(!removal_started(&stack, &host));
        let refused = remove(&stack, &host, &mut told, "site", true).unwrap_err();
        assert!(matches!(refused, Error::BackupExists), "{refused}");
        assert_eq!(host.did(), ["./backup.sh"]);

        host.backup_fails.store(false, Ordering::Relaxed);
        remove(&stack, &host, &mut told, "site", false).unwrap();
        assert_eq!(host.did().get(2..).unwrap(), gone());
        assert_eq!(host.file("removal-started").as_deref(), Some("1800000000"));
        assert!(removed(&stack, &host));
    }

    #[test]
    fn a_removal_that_was_cut_off_goes_on_and_makes_no_second_backup() {
        for (name, backup, word) in [("cut-plain", "", true), ("cut-backup", WITH_BACKUP, false)] {
            let (stack, host) = app(name, backup);
            let mut told = Told::default();
            host.rm_fails.store(true, Ordering::Relaxed);
            let cut = remove(&stack, &host, &mut told, "site", word).unwrap_err();
            assert!(matches!(cut, Error::Docker(_)), "{cut}");
            assert!(removal_started(&stack, &host) && !removed(&stack, &host));
            let before = host.did().len();

            // The rule about the word holds for the second request too.
            let refused = remove(&stack, &host, &mut told, "site", !word).unwrap_err();
            assert!(
                matches!(refused, Error::NoBackup | Error::BackupExists),
                "{refused}"
            );
            assert_eq!(host.did().len(), before);

            host.rm_fails.store(false, Ordering::Relaxed);
            remove(&stack, &host, &mut told, "site", word).unwrap();
            assert_eq!(host.did().get(before..).unwrap(), gone());
            assert!(removed(&stack, &host));
            let backups = host
                .did()
                .iter()
                .filter(|line| *line == "./backup.sh")
                .count();
            assert_eq!(backups, usize::from(!word));
        }
    }

    #[test]
    fn nothing_is_removed_for_another_name_or_beside_a_container_of_another_folder() {
        let (stack, host) = app("name", "");
        let mut told = Told::default();
        let wrong = remove(&stack, &host, &mut told, "sites", true).unwrap_err();
        assert!(matches!(wrong, Error::Name), "{wrong}");

        let (stack, mut host) = app("shared", "");
        host.shared = true;
        let foreign = remove(&stack, &host, &mut told, "site", true).unwrap_err();
        assert!(foreign.to_string().contains("another folder"), "{foreign}");
        assert_eq!(host.did(), [""; 0]);
        assert!(!removal_started(&stack, &host));
    }
}
