//! Restore drills: the newest backup is put back in a Docker project of its own, beside the stack, and looked at.
//! This file knows the archives of catalogue apps; [`own`] is for a stack with a backup command of its own.

mod own;

use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use data_encoding::HEXLOWER;
use serde_json::{json, Value};
use thiserror::Error;

use crate::asker::Asker;
use crate::catalogue::VALKEY_ENTRY;
use crate::config::Stack;
use crate::history::{Event, HistoryError};
use crate::machine::Machine;
use crate::restore_points::BackupName;
use crate::secret::{random, SealError};
use crate::{backup, compose, history, lock, probe};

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
    /// Neither a catalogue archive nor settings for a drill.
    #[error("a restore drill needs `backup.drill` for this environment, or a built-in catalogue backup and a supported image")]
    Catalogue,
    /// The services of the stack cannot be copied.
    #[error("the copy cannot be made: {0}")]
    Copy(String),
    /// The backups of the stack could not be listed.
    #[error("{0}")]
    List(String),
    /// The stack has no backup.
    #[error("there is no backup to try")]
    NoBackup,
    /// The copy did not start.
    #[error("the copy did not start: {0}")]
    StartCopy(String),
    /// A step of the drill failed.
    #[error("{0}")]
    Step(String),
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

/// What will be tried, once it is known that it can be.
enum Plan<'a> {
    Catalogue { image: String, recipe: Recipe },
    Own(Box<own::Drill<'a>>),
}

/// Puts the newest backup back beside the stack and looks at it, under a separate drill lock. The history
/// keeps that it began and how it ended; a stack that no drill can be made for gets no entry. What the
/// owner's steps write goes to `show`. The answer is the name of the backup, where the stack names them.
///
/// # Errors
/// If the backup could not be put back, the copy could not be verified or cleanup failed.
pub fn run(
    stack: &Stack,
    machine: &dyn Machine,
    by: Option<Asker>,
    show: &mut dyn FnMut(&str),
) -> Result<Option<BackupName>, DrillError> {
    let config = stack
        .settings
        .backup
        .as_ref()
        .and_then(|backup| backup.drill.as_ref());
    if config.is_none() && !backup::stops_app(stack) {
        return Err(DrillError::Catalogue);
    }
    let folder = history::folder(stack);
    let _lock = lock::hold(
        stack,
        &folder.join("restore-drill.lock"),
        "a restore drill is already running",
    )?;
    let place = Place {
        state: folder.join("restore-drill-project"),
        file: folder.join("restore-drill-copy.json"),
    };
    place.recover(machine)?;
    let plan = match config {
        Some(config) => Plan::Own(Box::new(own::Drill::plan(stack, machine, config)?)),
        None => catalogue(stack, machine)?,
    };
    let begun = Event::DrillStarted {
        time: machine.now(),
        by,
    };
    history::write(stack, machine, &begun)?;
    let result = match plan {
        Plan::Own(drill) => drill.run(machine, &place, show).map(Some),
        Plan::Catalogue { image, recipe } => {
            restore(stack, machine, &image, &recipe, &place).map(|()| None)
        }
    };
    let result = place.recover(machine).and(result);
    let ended = Event::DrillFinished {
        time: machine.now(),
        succeeded: result.is_ok(),
    };
    let written = history::write(stack, machine, &ended);
    // Why the drill failed says more than that this could not be written down.
    let backup = result?;
    written?;
    Ok(backup)
}

/// The image of a catalogue app, and how to try its archive.
fn catalogue(stack: &Stack, machine: &dyn Machine) -> Result<Plan<'static>, DrillError> {
    let project = compose::project(stack, machine).map_err(|_| DrillError::Source)?;
    let image = project
        .services
        .get("app")
        .and_then(|app| app.image.clone())
        .ok_or(DrillError::Catalogue)?;
    let recipe = recipe(&image).ok_or(DrillError::Catalogue)?;
    Ok(Plan::Catalogue { image, recipe })
}

/// Puts the newest archive back in a project of its own, and asks the service.
fn restore(
    stack: &Stack,
    machine: &dyn Machine,
    image: &str,
    recipe: &Recipe,
    place: &Place,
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
    let name = place.name(machine)?;
    let drill = Project {
        machine,
        name: &name,
        model: &model,
    };
    drill.verify(recipe.probe)
}

/// The private files that say which project belongs to the drill, so the next run can remove what a broken
/// one left.
struct Place {
    /// The name of the project; empty when there is none.
    state: PathBuf,
    /// The Compose file of a copy, with values of settings; empty when there is none.
    file: PathBuf,
}

impl Place {
    /// A new name, written down before anything is made under it.
    fn name(&self, machine: &dyn Machine) -> Result<String, DrillError> {
        let name = format!("{PROJECT_PREFIX}{}", HEXLOWER.encode(&random::<16>()?));
        machine
            .replace(&self.state, &name)
            .map_err(|_| DrillError::State)?;
        Ok(name)
    }

    /// Removes the project that is written down. Both files are there and empty afterwards.
    fn recover(&self, machine: &dyn Machine) -> Result<(), DrillError> {
        let name = text_of(machine, &self.state)?;
        let model = text_of(machine, &self.file)?;
        if !name.is_empty() {
            remove(machine, &name, &model)?;
            empty(machine, &self.state)?;
        }
        if !model.is_empty() {
            empty(machine, &self.file)?;
        }
        Ok(())
    }
}

/// The text of a private file, which is made when it is not there.
fn text_of(machine: &dyn Machine, path: &Path) -> Result<String, DrillError> {
    match machine.read(path) {
        Ok(text) => Ok(text),
        Err(error) if error.kind() == io::ErrorKind::NotFound => machine
            .create_private(path, "")
            .map(|()| String::new())
            .map_err(|_| DrillError::State),
        Err(_) => Err(DrillError::State),
    }
}

fn empty(machine: &dyn Machine, path: &Path) -> Result<(), DrillError> {
    machine.replace(path, "").map_err(|_| DrillError::State)
}

/// Removes everything of a drill project: containers, volumes and networks.
fn remove(machine: &dyn Machine, name: &str, model: &str) -> Result<(), DrillError> {
    if !name.strip_prefix(PROJECT_PREFIX).is_some_and(|id| {
        id.len() == 32
            && id
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    }) {
        return Err(DrillError::State);
    }
    // Names come from the private drill state. Neither model has external networks, external volumes or
    // names from the source app, and only a drill has a project of this name.
    let drill = Project {
        machine,
        name,
        model: if model.is_empty() {
            CLEANUP_MODEL
        } else {
            model
        },
    };
    drill
        .compose(
            &["down", "--volumes", "--remove-orphans", "--timeout", "10"],
            Duration::from_mins(2),
        )
        .map_err(|_| DrillError::Cleanup(name.to_owned()))
}

struct Project<'a> {
    machine: &'a dyn Machine,
    name: &'a str,
    model: &'a str,
}

impl Project<'_> {
    fn verify(&self, probe: &str) -> Result<(), DrillError> {
        self.compose(
            &["run", "--rm", "-T", "--no-deps", "snapshot"],
            Duration::from_mins(15),
        )
        .map_err(|_| DrillError::Expand)?;
        self.compose(&["up", "-d", "--no-deps", "app"], Duration::from_mins(5))
            .map_err(|_| DrillError::Start)?;
        for _ in 0..30 {
            let asked = self.compose(
                &["exec", "-T", "app", "sh", "-ec", probe],
                Duration::from_secs(5),
            );
            if asked.is_ok() {
                return Ok(());
            }
            self.machine.wait(Duration::from_secs(2));
        }
        Err(DrillError::Probe)
    }

    /// Runs `docker compose` for this project. The error is Docker's message, which can hold values of settings.
    fn compose(&self, args: &[&str], limit: Duration) -> Result<(), String> {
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
        match self.machine.feed("docker", &all, self.model, limit) {
            Ok(output) if output.success => Ok(()),
            Ok(output) => Err(output.stderr),
            Err(error) => Err(error.to_string()),
        }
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
    use std::cell::{Cell, RefCell};
    use std::collections::BTreeMap;

    use super::*;
    use crate::catalogue::BACKUP;
    use crate::history::History;
    use crate::machine::{Local, Output, RunError};

    /// The files of this machine, with a pretend Docker.
    struct Host {
        files: Local,
        restores: Cell<bool>,
        clock: Cell<u64>,
        /// The variables of each step, and what the feeds were asked.
        steps: RefCell<Vec<BTreeMap<String, String>>>,
        fed: RefCell<Vec<String>>,
        step_works: Cell<bool>,
    }

    impl Machine for Host {
        fn run(&self, program: &str, _: &[&str], _: Duration) -> Result<Output, RunError> {
            Ok(Output {
                success: true,
                stdout: if program == "sh" {
                    "100 old.sql\n300 new.sql\n200 middle.sql\n".to_owned()
                } else {
                    r#"{"services":{"app":{"image":"valkey/valkey:8.0-alpine"}}}"#.to_owned()
                },
                stderr: String::new(),
            })
        }
        fn feed(&self, _: &str, args: &[&str], _: &str, _: Duration) -> Result<Output, RunError> {
            self.fed.borrow_mut().push(args.join(" "));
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
            variables: &[(&str, &str)],
            show: &mut dyn FnMut(&str),
        ) -> Result<bool, RunError> {
            let mut variables: BTreeMap<_, _> = variables
                .iter()
                .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
                .collect();
            // What the step would find there while it runs.
            let model = std::fs::read_to_string(&variables["COMPOSE_FILE"]).unwrap();
            variables.insert("model".to_owned(), model);
            self.steps.borrow_mut().push(variables);
            show("relation \"notes\" does not exist");
            Ok(self.step_works.get())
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
            steps: RefCell::default(),
            fed: RefCell::default(),
            step_works: Cell::new(true),
        };
        let run = |stack: &Stack, host: &Host, by| run(stack, host, by, &mut |_| ());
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
    fn the_steps_of_an_owner_get_the_newest_backup_and_a_copy_that_goes_away() {
        let folder = std::env::temp_dir().join(format!("orcargo-own-drill-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join(crate::config::FILE_NAME);
        let load = |service: &str| {
            let settings = json!({"version": 1, "name": "shop", "environments": {"production": {
                "compose_file": "compose.yaml",
                "backup": {"max_age": "7d", "last_backup_command": "x", "command": "./backup.sh", "list_command": "list",
                           "drill": {"services": [service], "steps": ["./restore.sh", "./check.sh"]}},
            }}});
            std::fs::write(&file, settings.to_string()).unwrap();
            crate::config::load(&file, None).unwrap()
        };
        let host = Host {
            files: Local::new(folder.clone()),
            restores: Cell::new(true),
            clock: Cell::new(100),
            steps: RefCell::default(),
            fed: RefCell::default(),
            step_works: Cell::new(true),
        };
        // A service that cannot be copied says nothing about the backup, so no drill is written down.
        let other = load("db");
        run(&other, &host, None, &mut |_| ()).unwrap_err();
        assert_eq!(History::read(&other, &host).unwrap().drills, []);

        let stack = load("app");
        let backup = run(&stack, &host, None, &mut |_| ()).unwrap().unwrap();
        assert_eq!(backup.as_str(), "new.sql");
        let steps = host.steps.take();
        assert_eq!(steps.len(), 2);
        for step in &steps {
            let project = &step["COMPOSE_PROJECT_NAME"];
            assert!(project.starts_with(PROJECT_PREFIX));
            assert_eq!(step["ORCARGO_BACKUP"], "new.sql");
            assert_eq!(step["ORCARGO_UPDATE"], "");
            let model: Value = serde_json::from_str(&step["model"]).unwrap();
            assert_eq!(&model["name"], project);
        }
        let left =
            |name: &str| std::fs::read_to_string(history::folder(&stack).join(name)).unwrap();
        assert!(host.fed.take().last().unwrap().contains(" down --volumes"));
        assert_eq!(left("restore-drill-project"), "");
        assert_eq!(left("restore-drill-copy.json"), "");

        // A step that fails ends the drill, and the copy goes all the same.
        host.step_works.set(false);
        let error = run(&stack, &host, None, &mut |_| ()).unwrap_err();
        assert_eq!(
            error.to_string(),
            "`./restore.sh` failed: relation \"notes\" does not exist"
        );
        assert_eq!(host.steps.take().len(), 1);
        assert!(host.fed.take().last().unwrap().contains(" down --volumes"));
        assert_eq!(left("restore-drill-copy.json"), "");
        let drills = History::read(&stack, &host).unwrap().drills;
        let ended: Vec<_> = drills.iter().map(|drill| drill.succeeded).collect();
        assert_eq!(ended, [Some(true), Some(false)]);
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
