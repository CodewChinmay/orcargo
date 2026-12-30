//! Changing what an app from code says about itself: its data folder, the command before a start and its health
//! page. A new data folder is mounted at once, and what the app kept there inside its container moves along.

use std::path::Path;

use super::{backup, Change, History, Kind, Machine, Person, Stack, UpdateError};
use crate::code_app::Entries;
use crate::{compose, config};

/// Copies the folder of the app's container into the new volume, with a Compose file that is not in its place yet.
/// The container stays as it is, stopped. Only Orcargo made this volume, and the app never had it, so what an earlier
/// try left there goes first.
const MOVE: &str = r#"set -eu
umask 077
next="$(mktemp ./.orcargo-next.XXXXXXXX)"
moved="$(mktemp ./.orcargo-moved.XXXXXXXX)"
said="$(mktemp ./.orcargo-said.XXXXXXXX)"
trap 'rm -f "$next" "$moved" "$said"' EXIT
trap 'exit 130' INT TERM HUP
printf '%s' "$ORCARGO_COMPOSE" > "$next"
docker compose -f "$next" pull snapshot
docker compose stop app
empty='find /data -mindepth 1 -maxdepth 1 -exec rm -rf -- {} +'
if docker cp "$ORCARGO_APP:$ORCARGO_FOLDER/." - > "$moved" 2> "$said"; then
  docker compose -f "$next" run --rm -T --no-deps snapshot sh -ec "$empty; tar -C /data -xpf -" < "$moved"
elif grep -q 'Could not find the file' "$said"; then
  echo "The version that runs now has nothing at $ORCARGO_FOLDER, so the folder begins as the image has it."
  docker compose -f "$next" run --rm -T --no-deps snapshot sh -ec "$empty"
else
  cat "$said" >&2
  exit 1
fi
"#;

/// The service of an app from code.
const APP: &str = "app";

struct Files {
    compose: String,
    settings: String,
}

impl Files {
    fn read(stack: &Stack, machine: &dyn Machine) -> Result<Self, UpdateError> {
        let read = |path| {
            machine.read(path).map_err(|error| {
                UpdateError::Settings(format!("cannot read {}: {error}", path.display()))
            })
        };
        Ok(Self {
            compose: read(&stack.path(&stack.settings.compose_file))?,
            settings: read(&stack.file)?,
        })
    }

    fn write(&self, stack: &Stack, machine: &dyn Machine) -> Result<(), String> {
        let write = |path: &Path, text: &str| {
            machine
                .replace(path, text)
                .map_err(|error| format!("cannot write {}: {error}", path.display()))
        };
        write(&stack.path(&stack.settings.compose_file), &self.compose)?;
        write(&stack.file, &self.settings)
    }
}

/// What an app from code says about itself now.
///
/// # Errors
/// When its files cannot be read, or were changed by hand.
pub fn entries(stack: &Stack, machine: &dyn Machine) -> Result<Entries, UpdateError> {
    let files = Files::read(stack, machine)?;
    Ok(Entries::read(&files.compose, &files.settings)?)
}

/// Gives an app from code these answers. The lock of the stack must be held. Answers with the new settings, or with
/// nothing when it had these already.
///
/// # Errors
/// Why nothing was changed, or what failed and how things stand.
pub fn set_entries(
    stack: &Stack,
    machine: &dyn Machine,
    person: &mut dyn Person,
    new: &Entries,
) -> Result<Option<Stack>, UpdateError> {
    if crate::act::removal_started(stack, machine) {
        return Err(UpdateError::Removing);
    }
    let old = Files::read(stack, machine)?;
    let now = Entries::read(&old.compose, &old.settings)?;
    if now == *new {
        return Ok(None);
    }
    let files = Files {
        compose: new.compose(),
        settings: new.put_into(&old.settings, &now)?,
    };
    if now.data.is_some() && new.data.is_none() {
        return Err(UpdateError::Failed(
            "a data folder can be changed and not taken away, as the app would lose its data. Nothing was changed."
                .to_owned(),
        ));
    }
    let failed = |error| UpdateError::Failed(format!("{error}. Nothing was changed."));
    let loaded = || {
        config::load(&stack.file, Some(&stack.environment))
            .map_err(|error| UpdateError::Failed(error.to_string()))
    };
    let containers = if now.data == new.data {
        Vec::new()
    } else {
        compose::containers(stack, machine).map_err(failed)?
    };
    let Some(app) = containers.iter().find(|one| one.service == APP) else {
        put(&files, &old, stack, machine)?;
        return loaded().map(Some);
    };

    let history = History::read(stack, machine)?;
    // A first start that failed is the one change that a data folder can be the cure for.
    let open = history.attempts.last().filter(|last| !last.settled());
    if let Some(open) = open.filter(|open| open.kind != Kind::Install) {
        return Err(UpdateError::Failed(format!(
            "{}. Finish it or go back before the data folder changes. Nothing was changed.",
            open.sentence()
        )));
    }
    if let Some(data) = &new.data {
        data.is_not_the_code_of(machine, &app.image)
            .map_err(failed)?;
    }
    let ran = !matches!(app.state.as_str(), "exited" | "created" | "dead");
    person.changes();
    if now.data.is_none() {
        let folder = new.data.as_ref().map_or("", |folder| folder.as_str());
        person.show(&format!(
            "The app stops while its data moves from {folder} in the container to a volume."
        ));
        if let Err(reason) = move_and_back_up(stack, machine, person, &files, &app.name, folder) {
            // The container is still the one from before, with everything in it.
            let back = old.write(stack, machine).and_then(|()| {
                if ran {
                    compose::control(machine, "start", &app.name)
                } else {
                    Ok(())
                }
            });
            return Err(UpdateError::Failed(match back {
                Ok(()) => format!("{reason}. The app is as it was before."),
                Err(second) => format!(
                    "{reason}; then the app did not start again: {second}. Its container still has the data: do not remove it."
                ),
            }));
        }
    } else {
        put(&files, &old, stack, machine)?;
    }

    let stack = loaded()?;
    let mut change = Change::new(&stack, machine, person)?;
    change.running_is_enough = true;
    let version = super::version::current(&change.settings, change.setting)?;
    let started = if ran && open.is_none() {
        change.start(&version).map(drop)
    } else {
        // Its container must get the volume all the same, or a later start would write beside it.
        change.steps(&["docker compose up --no-start app".to_owned()], &version)
    };
    match started {
        Ok(()) => Ok(Some(stack)),
        Err(reason) => Err(UpdateError::Failed(format!(
            "{reason}\n\nThe data folder is set and its data is in the volume `data` of the app, but {version} did not start well with it."
        ))),
    }
}

/// Writes both files, or leaves both as they were.
fn put(new: &Files, old: &Files, stack: &Stack, machine: &dyn Machine) -> Result<(), UpdateError> {
    new.write(stack, machine).map_err(|error| {
        UpdateError::Failed(match old.write(stack, machine) {
            Ok(()) => format!("{error}. Nothing was changed."),
            Err(second) => format!("{error}; and the files from before are not back: {second}"),
        })
    })
}

/// Moves the data into the volume, puts the files in their places, and makes the first backup from the volume while
/// the app still stands.
fn move_and_back_up(
    stack: &Stack,
    machine: &dyn Machine,
    person: &mut dyn Person,
    files: &Files,
    app: &str,
    folder: &str,
) -> Result<(), String> {
    let variables = [
        ("ORCARGO_COMPOSE", files.compose.as_str()),
        ("ORCARGO_APP", app),
        ("ORCARGO_FOLDER", folder),
    ];
    let mut last = String::new();
    let moved = machine.step(MOVE, &variables, &mut |line| {
        person.show(&format!("  {line}"));
        if !line.trim().is_empty() {
            line.clone_into(&mut last);
        }
    });
    if person.stopped() {
        return Err("it was stopped with Ctrl-C".to_owned());
    }
    match moved {
        Ok(true) => {}
        Ok(false) => return Err(format!("the data could not be moved: {last}")),
        Err(error) => return Err(format!("the data could not be moved: {error}")),
    }
    files.write(stack, machine)?;
    let stack =
        config::load(&stack.file, Some(&stack.environment)).map_err(|error| error.to_string())?;
    let by = person.asker();
    backup::under_lock(&stack, machine, by, false).map_err(|error| error.to_string())?;
    person.show("A first backup of the volume was made.");
    if person.stopped() {
        return Err("it was stopped with Ctrl-C".to_owned());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::path::PathBuf;
    use std::time::Duration;

    use super::*;
    use crate::history::{self, Event};
    use crate::machine::{Local, Output, RunError};

    /// A stack whose files are real and whose Docker answers from here.
    struct Pretend {
        files: Local,
        folder: PathBuf,
        /// Whether the app has a container, and its state.
        state: Cell<Option<&'static str>>,
        code: Cell<&'static str>,
        /// A step that holds this text fails.
        breaks: Cell<&'static str>,
        did: RefCell<Vec<String>>,
        clock: Cell<u64>,
    }

    impl Drop for Pretend {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.folder).unwrap();
        }
    }

    impl Pretend {
        fn new(name: &str) -> Self {
            let folder =
                std::env::temp_dir().join(format!("orcargo-entries-{}-{name}", std::process::id()));
            std::fs::create_dir_all(folder.join("backups")).unwrap();
            let one = Entries::default();
            let draft = one.draft("orcargo-code/abc", &"1".parse().unwrap());
            let settings = format!(
                "version: 1\nname: 'blog'\nenvironments:\n  default:\n    compose_file: compose.yaml\n    env_file: .env\n{}",
                draft.settings
            );
            for (name, text) in [
                ("compose.yaml", &draft.compose),
                (".env", &draft.env),
                ("orcargo.yaml", &settings),
            ] {
                std::fs::write(folder.join(name), text).unwrap();
            }
            let stack = config::load(&folder.join("orcargo.yaml"), None).unwrap();
            crate::lock::make_folder(&stack).unwrap();
            Self {
                files: Local::new(folder.clone()),
                folder,
                state: Cell::new(Some("running")),
                code: Cell::new("/app"),
                breaks: Cell::new("nothing"),
                did: RefCell::default(),
                clock: Cell::new(1_800_000_000),
            }
        }

        fn stack(&self) -> Stack {
            config::load(&self.folder.join("orcargo.yaml"), None).unwrap()
        }

        fn files(&self) -> (String, String) {
            let read = |name| std::fs::read_to_string(self.folder.join(name)).unwrap();
            (read("compose.yaml"), read("orcargo.yaml"))
        }

        fn set(&self, new: &Entries) -> Result<Option<Stack>, UpdateError> {
            set_entries(&self.stack(), self, &mut Quiet, new)
        }

        fn did(&self) -> String {
            self.did.borrow().join(", ")
        }
    }

    struct Quiet;

    impl Person for Quiet {
        fn show(&mut self, _: &str) {}
        fn agrees(&mut self, _: &str) -> bool {
            unreachable!("it asks nothing")
        }
    }

    impl Machine for Pretend {
        fn run(&self, program: &str, args: &[&str], _: Duration) -> Result<Output, RunError> {
            let line = format!("{program} {}", args.join(" "));
            let mut stdout = String::new();
            if line.contains("ps -a") {
                if let Some(state) = self.state.get() {
                    stdout = format!(
                        r#"{{"Name":"blog-app-1","Service":"app","Image":"orcargo-code/abc:1","State":"{state}"}}"#
                    );
                }
            } else if line.contains("WorkingDir") {
                self.code.get().clone_into(&mut stdout);
            } else if line.contains("cat backups/latest") {
                stdout = self.clock.get().to_string();
            } else if line.ends_with(" up -d") || line.starts_with("docker start") {
                let up = line.ends_with(" up -d");
                self.did
                    .borrow_mut()
                    .push(if up { "up".to_owned() } else { line.clone() });
                self.state.set(Some("running"));
            } else if line.contains("config --format") {
                stdout = r#"{"name":"blog","services":{"app":{"image":"orcargo-code/abc:1"}}}"#
                    .to_owned();
            }
            Ok(Output {
                success: !line.starts_with("docker inspect --type container"),
                stdout,
                stderr: String::new(),
            })
        }
        fn step(
            &self,
            line: &str,
            _: &[(&str, &str)],
            _: &mut dyn FnMut(&str),
        ) -> Result<bool, RunError> {
            self.clock.set(self.clock.get() + 5);
            let name = match line {
                MOVE => "move",
                crate::catalogue::BACKUP => "backup",
                other => other,
            };
            self.did.borrow_mut().push(name.to_owned());
            if name == "move" {
                self.state.set(Some("exited"));
            }
            Ok(!name.contains(self.breaks.get()))
        }
        fn read(&self, path: &Path) -> std::io::Result<String> {
            self.files.read(path)
        }
        fn replace(&self, path: &Path, text: &str) -> std::io::Result<()> {
            self.files.replace(path, text)
        }
        fn append(&self, path: &Path, line: &str) -> std::io::Result<()> {
            self.files.append(path, line)
        }
        fn feed(&self, _: &str, _: &[&str], _: &str, _: Duration) -> Result<Output, RunError> {
            unreachable!()
        }
        fn create(&self, _: &Path, _: &str) -> std::io::Result<()> {
            unreachable!()
        }
        fn list(&self, _: &Path) -> std::io::Result<Vec<String>> {
            unreachable!()
        }
        fn has_variable(&self, _: &str) -> bool {
            false
        }
        fn locked(&self, _: &Path) -> bool {
            false
        }
        fn wait(&self, time: Duration) {
            self.clock.set(self.clock.get() + time.as_secs());
        }
        fn exists(&self, path: &Path) -> bool {
            path.exists()
        }
        fn port_in_use(&self, _: &str, _: u16) -> bool {
            false
        }
        fn now(&self) -> u64 {
            self.clock.get()
        }
    }

    fn data(folder: &str) -> Entries {
        Entries {
            data: Some(folder.to_owned().try_into().unwrap()),
            ..Entries::default()
        }
    }

    #[test]
    fn data_moves_and_is_backed_up_before_the_container_that_held_it_goes() {
        let machine = Pretend::new("moves");
        machine.set(&data("/data")).unwrap().unwrap();
        assert_eq!(machine.did(), "move, backup, up");
        assert_eq!(entries(&machine.stack(), &machine).unwrap(), data("/data"));
        assert!(machine.set(&data("/data")).unwrap().is_none());
        // The volume is there already; it is only mounted at another place.
        machine.did.borrow_mut().clear();
        machine.set(&data("/store")).unwrap();
        assert_eq!(machine.did(), "up");
        let error = machine.set(&Entries::default()).unwrap_err();
        assert!(error.to_string().contains("not taken away"), "{error}");
    }

    #[test]
    fn a_move_that_fails_leaves_the_app_with_its_old_files_and_container() {
        for breaks in ["move", "backup"] {
            for state in ["running", "exited"] {
                let machine = Pretend::new(&format!("fails-{breaks}-{state}"));
                machine.breaks.set(breaks);
                machine.state.set(Some(state));
                let before = machine.files();
                let error = machine.set(&data("/data")).unwrap_err();
                assert!(error.to_string().ends_with("as it was before."), "{error}");
                assert_eq!(machine.files(), before);
                assert!(!machine.did.borrow().iter().any(|one| one == "up"));
                assert_eq!(
                    machine.did().contains("docker start blog-app-1"),
                    state == "running"
                );
            }
        }
    }

    #[test]
    fn a_stopped_app_gets_its_volume_and_stays_stopped() {
        let machine = Pretend::new("stopped");
        machine.state.set(Some("exited"));
        machine.set(&data("/data")).unwrap();
        assert_eq!(
            machine.did(),
            "move, backup, docker compose up --no-start app"
        );
    }

    #[test]
    fn answers_about_the_next_version_touch_no_container() {
        let machine = Pretend::new("answers");
        let new = Entries {
            before: Some("./migrate".to_owned().try_into().unwrap()),
            health: Some("3000/health".to_owned().try_into().unwrap()),
            data: None,
        };
        machine.set(&new).unwrap();
        assert_eq!(entries(&machine.stack(), &machine).unwrap(), new);
        machine.state.set(None);
        machine.set(&data("/data")).unwrap();
        assert_eq!(
            machine.did(),
            "",
            "an app that never started has nothing to move"
        );
    }

    #[test]
    fn a_folder_is_refused_before_anything_changes() {
        let machine = Pretend::new("refused");
        let before = machine.files();
        for (code, folder) in [("/app", "/app"), ("/srv/app/src/", "/srv/app")] {
            machine.code.set(code);
            let error = machine.set(&data(folder)).unwrap_err();
            assert!(error.to_string().contains("where the code is"), "{error}");
        }
        machine.code.set("/application");
        history::write(
            &machine.stack(),
            &machine,
            &Event::Started {
                time: 1,
                kind: Kind::Update,
                from: "1".parse().unwrap(),
                to: "2".parse().unwrap(),
                first: 1,
                before: None,
                by: None,
                deployment: None,
                files: None,
                let_through: None,
            },
        )
        .unwrap();
        let error = machine.set(&data("/app")).unwrap_err();
        assert!(
            error.to_string().contains("Finish it or go back"),
            "{error}"
        );
        assert_eq!((machine.files(), machine.did()), (before, String::new()));
    }
}
