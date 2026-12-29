//! Select the finished catalogue archive to verify.

use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use data_encoding::HEXLOWER;
use serde_json::{json, Value};
use thiserror::Error;

use crate::asker::Asker;
use crate::catalogue::{BACKUP, VALKEY_ENTRY};
use crate::config::Stack;
use crate::history::{Event, HistoryError};
use crate::machine::Machine;
use crate::secret::{random, SealError};
use crate::{compose, history, lock, probe};

const PROJECT_PREFIX: &str = "orcargo-drill-";
const CLEANUP_MODEL: &str = r#"{
  "services": {
    "app": {"image":"busybox:1.37","network_mode":"none","volumes":["drill:/data"]},
    "snapshot":{"image":"busybox:1.37","network_mode":"none","volumes":["drill:/data"]}
  },
  "volumes": {"drill":{}}
}"#;

/// A restore drill outcome or the reason it could not be verified.
#[derive(Debug, Error)]
pub enum DrillError {
    /// Only the built-in catalogue archive format is supported.
    #[error("a restore drill needs a built-in catalogue backup and a supported image")]
    Catalogue,
    /// Archive selection failed.
    #[error(transparent)]
    Archive(#[from] ArchiveError),
    /// A second drill is running or the lock cannot be used.
    #[error(transparent)]
    Lock(#[from] lock::LockError),
    /// An isolated Docker project could not be named.
    #[error(transparent)]
    Random(#[from] SealError),
    /// The source settings or image were not readable.
    #[error("could not read the catalogue image or settings")]
    Source,
    /// The archive could not be loaded into the test volume.
    #[error("could not expand and verify the archive in an isolated volume")]
    Expand,
    /// The restored container could not start.
    #[error("could not start the isolated restored service")]
    Start,
    /// The restored app did not respond.
    #[error("the restored service did not pass its readiness probe")]
    Probe,
    /// Cleanup did not complete. Other projects were outside its scope.
    #[error("could not clean up the test project {0}")]
    Cleanup(String),
    /// The drill could not durably record which isolated project it owns.
    #[error("could not read or write the restore drill state")]
    State,
    /// Its start or its result could not be written into the history.
    #[error(transparent)]
    History(#[from] HistoryError),
}

struct Recipe {
    path: &'static str,
    marker: &'static str,
    probe: &'static str,
    keys: &'static [&'static str],
    entrypoint: Option<&'static str>,
}

fn recipe(image: &str) -> Option<Recipe> {
    let (name, tag) = image.split_once(':')?;
    let _: crate::version::Version = tag.parse().ok()?;
    let (path, marker, probe, keys, entrypoint): (_, _, _, &[_], _) = match name {
        "postgres" if tag.starts_with("17.") || tag == "17-alpine" => (
            "/var/lib/postgresql/data",
            "PG_VERSION",
            r#"psql -U "$POSTGRES_USER" -d "$POSTGRES_DB" -Atqc 'SELECT 1'"#,
            &["POSTGRES_USER", "POSTGRES_DB", "POSTGRES_PASSWORD"],
            None,
        ),
        "mariadb" if tag.starts_with("11.4.") || tag == "11.4" => (
            "/var/lib/mysql",
            "ibdata1",
            "healthcheck.sh --connect --innodb_initialized",
            &[
                "MARIADB_DATABASE",
                "MARIADB_USER",
                "MARIADB_PASSWORD",
                "MARIADB_ROOT_PASSWORD",
            ],
            None,
        ),
        "valkey/valkey" if tag.starts_with("8.0.") || tag == "8.0-alpine" => (
            "/data",
            "appendonlydir",
            r#"test "$(valkey-cli --raw ping)" = PONG"#,
            &["REDISCLI_AUTH"],
            Some(VALKEY_ENTRY),
        ),
        "louislam/uptime-kuma" if tag == "2-slim" || tag.starts_with("2.") => (
            "/app/data",
            "upload",
            r#"node -e 'fetch("http://127.0.0.1:3001/").then(r => {if (!r.ok) process.exit(1)}).catch(() => process.exit(1))'"#,
            &[],
            None,
        ),
        "gitea/gitea" if tag.starts_with("1.26.") || tag == "1.26" => (
            "/data",
            "gitea/conf/app.ini",
            "wget -q -O /dev/null http://127.0.0.1:3000/",
            &["GITEA__server__DISABLE_SSH"],
            None,
        ),
        _ => return None,
    };
    Some(Recipe {
        path,
        marker,
        probe,
        keys,
        entrypoint,
    })
}

/// Restore and probe the latest catalogue archive under a separate drill lock. The history keeps
/// that it began and how it ended; a stack that no drill can be made for gets no entry.
///
/// # Errors
/// If the archive could not be restored, the service could not be verified or cleanup failed.
pub fn run(stack: &Stack, machine: &dyn Machine, by: Option<Asker>) -> Result<(), DrillError> {
    if stack
        .settings
        .backup
        .as_ref()
        .and_then(|backup| backup.command.as_deref())
        != Some(BACKUP)
    {
        return Err(DrillError::Catalogue);
    }
    let folder = history::folder(stack);
    let _lock = lock::hold(
        stack,
        &folder.join("restore-drill.lock"),
        "a restore drill is already running",
    )?;
    let state = folder.join("restore-drill-project");
    recover(machine, &state)?;
    let project = compose::project(stack, machine).map_err(|_| DrillError::Source)?;
    let image = project
        .services
        .get("app")
        .and_then(|app| app.image.as_deref())
        .ok_or(DrillError::Catalogue)?;
    let recipe = recipe(image).ok_or(DrillError::Catalogue)?;
    let begun = Event::DrillStarted {
        time: machine.now(),
        by,
    };
    history::write(stack, machine, &begun)?;
    let result = restore(stack, machine, image, &recipe, &state);
    let ended = Event::DrillFinished {
        time: machine.now(),
        succeeded: result.is_ok(),
    };
    // Why the drill failed says more than that this could not be written down.
    result.and(history::write(stack, machine, &ended).map_err(Into::into))
}

/// Puts the newest archive back in a project of its own, asks the service, and cleans up.
fn restore(
    stack: &Stack,
    machine: &dyn Machine,
    image: &str,
    recipe: &Recipe,
    state: &Path,
) -> Result<(), DrillError> {
    let archive = latest_archive(&stack.folder, machine)?;
    let archive = archive
        .to_str()
        .ok_or(DrillError::Source)?
        .replace('$', "$$");
    let settings = probe::settings(stack, machine).map_err(|_| DrillError::Source)?;
    let environment: serde_json::Map<String, Value> = recipe
        .keys
        .iter()
        .filter_map(|key| {
            settings
                .get(key)
                .map(|value| ((*key).to_owned(), json!(value.replace('$', "$$"))))
        })
        .collect();
    let mut app = serde_json::Map::from_iter([
        ("image".into(), json!(image)),
        ("network_mode".into(), json!("none")),
        ("environment".into(), Value::Object(environment)),
        ("volumes".into(), json!([format!("drill:{}", recipe.path)])),
    ]);
    if let Some(entrypoint) = recipe.entrypoint {
        app.insert("entrypoint".into(), json!(["sh", "-ec", entrypoint]));
    }
    let command = format!(
        "tar -C /data -xpf /archive && test -e /data/{}",
        recipe.marker
    );
    let model = json!({
        "services": {
            "app": app,
            "snapshot": {
                "image": "busybox:1.37",
                "network_mode": "none",
                "read_only": true,
                "command": ["sh", "-ec", command],
                "volumes": [
                    "drill:/data",
                    {"type": "bind", "source": archive, "target": "/archive",
                     "read_only": true, "bind": {"create_host_path": false}}
                ]
            }
        },
        "volumes": {"drill": {}}
    })
    .to_string();
    let name = format!("{PROJECT_PREFIX}{}", HEXLOWER.encode(&random::<16>()?));
    machine
        .replace(state, &name)
        .map_err(|_| DrillError::State)?;
    let drill = Project {
        machine,
        name: &name,
        model: &model,
    };
    let result = drill.verify(recipe.probe);
    recover(machine, state)?;
    result
}

fn recover(machine: &dyn Machine, state: &Path) -> Result<(), DrillError> {
    let name = match machine.read(state) {
        Ok(name) if name.is_empty() => return Ok(()),
        Ok(name) => name,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return machine
                .create_private(state, "")
                .map_err(|_| DrillError::State);
        }
        Err(_) => return Err(DrillError::State),
    };
    if !name.strip_prefix(PROJECT_PREFIX).is_some_and(|id| {
        id.len() == 32
            && id
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    }) {
        return Err(DrillError::State);
    }
    // Names come from the private drill state. The generated cleanup model has no host mounts,
    // external networks, external volumes or names from the source app.
    let drill = Project {
        machine,
        name: &name,
        model: CLEANUP_MODEL,
    };
    if !drill.compose(
        &["down", "--volumes", "--timeout", "10"],
        Duration::from_mins(2),
    ) {
        return Err(DrillError::Cleanup(name));
    }
    machine.replace(state, "").map_err(|_| DrillError::State)
}

struct Project<'a> {
    machine: &'a dyn Machine,
    name: &'a str,
    model: &'a str,
}

impl Project<'_> {
    fn verify(&self, probe: &str) -> Result<(), DrillError> {
        if !self.compose(
            &["run", "--rm", "-T", "--no-deps", "snapshot"],
            Duration::from_mins(15),
        ) {
            return Err(DrillError::Expand);
        }
        if !self.compose(&["up", "-d", "--no-deps", "app"], Duration::from_mins(5)) {
            return Err(DrillError::Start);
        }
        for _ in 0..30 {
            if self.compose(
                &["exec", "-T", "app", "sh", "-ec", probe],
                Duration::from_secs(5),
            ) {
                return Ok(());
            }
            self.machine.wait(Duration::from_secs(2));
        }
        Err(DrillError::Probe)
    }

    fn compose(&self, args: &[&str], limit: Duration) -> bool {
        let mut all = vec![
            "compose",
            "--env-file",
            "/dev/null",
            "-p",
            self.name,
            "-f",
            "-",
        ];
        all.extend_from_slice(args);
        self.machine
            .feed("docker", &all, self.model, limit)
            .is_ok_and(|output| output.success)
    }
}

/// Why the catalogue archive could not be found.
#[derive(Debug, Error)]
pub enum ArchiveError {
    /// No completed manual or update archive exists.
    #[error("no finished catalogue archive was found")]
    NoArchive,
    /// The backup folder or a candidate could not be read.
    #[error("cannot inspect catalogue backup archives: {0}")]
    File(#[from] io::Error),
}

/// Choose the latest finished catalogue archive by its modification time.
///
/// # Errors
/// If no archive exists or candidates cannot be inspected.
pub fn latest_archive(root: &Path, machine: &dyn Machine) -> Result<PathBuf, ArchiveError> {
    let folder = root.join("backups");
    let names = match machine.list(&folder) {
        Ok(names) => names,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(ArchiveError::NoArchive);
        }
        Err(error) => return Err(error.into()),
    };
    let mut latest: Option<(SystemTime, PathBuf)> = None;
    for name in names.into_iter().filter(|name| is_archive(name)) {
        let path = folder.join(name);
        let Some(modified) = machine.nonempty_file_time(&path)? else {
            continue;
        };
        let candidate = (modified, path);
        if latest.as_ref().is_none_or(|latest| &candidate > latest) {
            latest = Some(candidate);
        }
    }
    latest.map(|(_, path)| path).ok_or(ArchiveError::NoArchive)
}

/// Whether a name is one that the backup script of a catalogue app gives a finished archive.
pub(crate) fn is_archive(name: &str) -> bool {
    if let Some(suffix) = name.strip_prefix("manual.") {
        return suffix.len() == 8 && suffix.bytes().all(|byte| byte.is_ascii_alphanumeric());
    }
    name.strip_prefix("update-")
        .and_then(|name| name.strip_suffix(".tar"))
        .is_some_and(|time| !time.is_empty() && time.bytes().all(|byte| byte.is_ascii_digit()))
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;
    use crate::history::History;
    use crate::machine::{Local, Output, RunError};

    /// The files of this machine, with a pretend Docker.
    struct Host {
        files: Local,
        restores: Cell<bool>,
        clock: Cell<u64>,
    }

    impl Machine for Host {
        fn run(&self, _: &str, _: &[&str], _: Duration) -> Result<Output, RunError> {
            Ok(Output {
                success: true,
                stdout: r#"{"services":{"app":{"image":"valkey/valkey:8.0-alpine"}}}"#.to_owned(),
                stderr: String::new(),
            })
        }
        fn feed(&self, _: &str, _: &[&str], _: &str, _: Duration) -> Result<Output, RunError> {
            Ok(Output {
                success: self.restores.get(),
                ..Output::default()
            })
        }
        fn now(&self) -> u64 {
            self.clock.set(self.clock.get() + 1);
            self.clock.get()
        }
        fn step(
            &self,
            _: &str,
            _: &[(&str, &str)],
            _: &mut dyn FnMut(&str),
        ) -> Result<bool, RunError> {
            unreachable!("a drill runs no line of the settings file")
        }
        fn read(&self, path: &Path) -> io::Result<String> {
            self.files.read(path)
        }
        fn replace(&self, path: &Path, text: &str) -> io::Result<()> {
            self.files.replace(path, text)
        }
        fn create(&self, path: &Path, text: &str) -> io::Result<()> {
            self.files.create(path, text)
        }
        fn create_private(&self, path: &Path, text: &str) -> io::Result<()> {
            self.files.create_private(path, text)
        }
        fn list(&self, folder: &Path) -> io::Result<Vec<String>> {
            self.files.list(folder)
        }
        fn nonempty_file_time(&self, path: &Path) -> io::Result<Option<SystemTime>> {
            self.files.nonempty_file_time(path)
        }
        fn append(&self, path: &Path, line: &str) -> io::Result<()> {
            self.files.append(path, line)
        }
        fn has_variable(&self, _: &str) -> bool {
            false
        }
        fn locked(&self, _: &Path) -> bool {
            false
        }
        fn wait(&self, _: Duration) {}
        fn exists(&self, path: &Path) -> bool {
            self.files.exists(path)
        }
        fn port_in_use(&self, _: &str, _: u16) -> bool {
            false
        }
    }

    #[test]
    fn the_history_keeps_every_drill_and_how_it_ended() {
        let folder = std::env::temp_dir().join(format!("orcargo-drill-{}", std::process::id()));
        std::fs::create_dir_all(folder.join("backups")).unwrap();
        let file = folder.join(crate::config::FILE_NAME);
        let settings = |command: &str| {
            json!({"version": 1, "name": "cache", "environments": {"production": {
                "compose_file": "compose.yaml",
                "backup": {"max_age": "7d", "last_backup_command": "cat backups/latest", "command": command},
            }}})
        };
        let load = |command| {
            std::fs::write(&file, settings(command).to_string()).unwrap();
            crate::config::load(&file, None).unwrap()
        };
        let host = Host {
            files: Local::new(folder.clone()),
            restores: Cell::new(false),
            clock: Cell::new(100),
        };
        let user = "ann".to_owned();
        let by = Some(Asker::Terminal { user, key: None });
        // Another backup command: no drill is made, and none is written down.
        let other = load("./backup.sh");
        run(&other, &host, by.clone()).unwrap_err();
        assert_eq!(History::read(&other, &host).unwrap().drills, []);

        let stack = load(BACKUP);
        // No archive, then one that does not come back, then one that does.
        run(&stack, &host, by.clone()).unwrap_err();
        std::fs::write(folder.join("backups/manual.A1234567"), "archive").unwrap();
        run(&stack, &host, by.clone()).unwrap_err();
        host.restores.set(true);
        // The project that could not be removed goes first.
        run(&stack, &host, by.clone()).unwrap();
        let drills = History::read(&stack, &host).unwrap().drills;
        let ended: Vec<_> = drills.iter().map(|drill| drill.succeeded).collect();
        assert_eq!(ended, [Some(false), Some(false), Some(true)]);
        assert!(drills.iter().all(|drill| drill.by == by
            && drill
                .finished
                .is_some_and(|finished| finished > drill.started)));
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn accepts_only_catalogue_archive_names() {
        assert!(is_archive("update-123.tar"));
        assert!(is_archive("manual.A1234567"));
        assert!(!is_archive(".partial.A1234567"));
        assert!(!is_archive("latest"));
        assert!(!is_archive("update-../other.tar"));
    }
}
