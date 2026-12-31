//! `orcargo panel backup` and `restore`, on real folders and a real database.

#![allow(clippy::unwrap_used, reason = "a panic here is the failure report")]

use std::fs::Permissions;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;

use orcargo::apps::{self, Name, Source};
use orcargo::machine::Local;
use orcargo::panel_backup::{self as panel, Error};
use orcargo::people::Moment;
use orcargo::secret::Secret;
use orcargo::store::{Store, DATABASE};
use rusqlite::Connection;

const PASSPHRASE: &str = "a long enough passphrase";
const APP_SECRET: &str = "DB_PASSWORD=plain-words-to-look-for";

fn words(text: &str) -> Secret {
    Secret::from(text.as_bytes().to_vec())
}

/// The folders of one test. The folder of an app is refused under a shared one such as `/tmp`.
struct Place(PathBuf);

impl Place {
    fn new(name: &str) -> Self {
        let shared = Path::new(env!("CARGO_TARGET_TMPDIR"));
        let top = shared.join(format!("panel-backup-{}-{name}", std::process::id()));
        std::fs::create_dir_all(top.join("elsewhere")).unwrap();
        for folder in [shared, &top] {
            std::fs::set_permissions(folder, Permissions::from_mode(0o755)).unwrap();
        }
        Self(top.canonicalize().unwrap())
    }

    fn data(&self) -> PathBuf {
        self.0.join("data")
    }

    fn elsewhere(&self) -> PathBuf {
        self.0.join("elsewhere")
    }

    /// A panel with one person who is signed in, an open link, a key for programs, and one app.
    fn panel(&self) -> (Store, PathBuf) {
        let mut store = Store::create(&self.data()).unwrap();
        let source = Source {
            compose: "services: {app: {image: busybox}}\n",
            env: APP_SECRET,
        };
        let name = Name::parse("site".to_owned()).unwrap();
        let machine = Local::new(self.0.clone());
        let app = apps::make(&mut store, &machine, name, source, None, Moment(1)).unwrap();
        self.sql(
            "INSERT INTO people (name, role) VALUES ('ann', 3);
             INSERT INTO sessions (hash, person, made, seen, confirmed) VALUES (x'01', 1, 1, 1, 1);
             INSERT INTO links (hash, person, ends) VALUES (x'02', 1, 9999999999);
             INSERT INTO keys (person, name, role, hash, made, ends) VALUES (1, 'ci', 0, x'03', 1, 9999999999);",
        );
        let own = app.folder.join(".orcargo/default");
        std::fs::create_dir_all(&own).unwrap();
        std::fs::write(own.join("history.jsonl"), "{}\n").unwrap();
        std::fs::write(own.join("lock"), "").unwrap();
        (store, app.folder)
    }

    fn sql(&self, text: &str) {
        let connection = Connection::open(self.data().join(DATABASE)).unwrap();
        connection.execute_batch(text).unwrap();
    }

    fn count(&self, table: &str) -> i64 {
        Connection::open(self.data().join(DATABASE))
            .unwrap()
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
                row.get(0)
            })
            .unwrap()
    }

    fn backup(&self, now: u64) -> panel::Made {
        panel::make(&self.data(), &self.elsewhere(), &words(PASSPHRASE), now).unwrap()
    }

    fn lose(&self) {
        std::fs::remove_dir_all(self.data()).unwrap();
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}

fn rights(path: &Path) -> u32 {
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[test]
fn a_lost_panel_comes_back_whole_and_with_nobody_signed_in() {
    let place = Place::new("whole");
    let (mut store, app) = place.panel();
    std::fs::create_dir(app.join("backups")).unwrap();
    std::fs::write(app.join("backups/manual.A1234567"), "a large archive").unwrap();
    // A build is going on: the code of the app is large, and not the panel's to keep.
    let own = app.join(".orcargo/default");
    std::fs::create_dir(own.join("build-20260102-030405")).unwrap();
    std::fs::write(own.join("build-20260102-030405/main.c"), "code").unwrap();
    std::fs::write(own.join("build-20260102-030405.zip"), "code").unwrap();
    // The storage for copies comes along, so the panel sends again once it is back.
    let storage = place.data().join(".orcargo/panel");
    std::fs::create_dir_all(&storage).unwrap();
    std::fs::write(storage.join("backup-copy.env"), "RESTIC_PASSWORD=x").unwrap();
    std::fs::write(storage.join("history.jsonl"), "{}\n").unwrap();
    // The panel still has the database open, and what it wrote last is only in the log.
    let made = place.backup(100);
    assert_eq!(rights(&made.path), 0o600);
    assert_eq!((made.contents.people, made.contents.apps), (1, 1));
    assert_eq!(made.archives, [app.join("backups")]);
    let file = std::fs::read(&made.path).unwrap();
    let holds = |text: &[u8]| file.windows(text.len()).any(|at| at == text);
    assert!(!holds(b"plain-words") && !holds(b"cGxhaW4td29yZHM") && !holds(b"site"));
    let key = std::fs::read(place.data().join("secret.key")).unwrap();
    store.vault().unwrap();
    drop(store);

    place.lose();
    let backup = panel::open(&made.path, &words(PASSPHRASE)).unwrap();
    backup.put_back(&place.data()).unwrap();
    assert_eq!(
        std::fs::read_to_string(app.join(".env")).unwrap(),
        APP_SECRET
    );
    assert!(app.join(".orcargo/default/history.jsonl").exists());
    assert_eq!(rights(&storage.join("backup-copy.env")), 0o600);
    assert!(!storage.join("history.jsonl").exists());
    for left_out in [
        "backups",
        ".orcargo/default/lock",
        ".orcargo/default/build-20260102-030405",
        ".orcargo/default/build-20260102-030405.zip",
    ] {
        assert!(!app.join(left_out).exists(), "{left_out}");
    }
    assert_eq!((rights(&app), rights(&app.join(".env"))), (0o700, 0o600));
    assert_eq!(std::fs::read(place.data().join("secret.key")).unwrap(), key);
    for (table, rows) in [("people", 1), ("keys", 1), ("sessions", 0), ("links", 0)] {
        assert_eq!(place.count(table), rows, "{table}");
    }
    // The program itself takes it: the rights, the key and the app are as they must be.
    let mut store = Store::existing(&place.data()).unwrap().unwrap();
    store.vault().unwrap();
    let listed = orcargo::stacks::listed(&store).unwrap();
    assert!(listed.iter().all(|one| one.stack.is_some()), "{listed:?}");
}

#[test]
fn a_file_that_is_not_right_is_told_and_puts_nothing_back() {
    let place = Place::new("wrong");
    drop(place.panel());
    let made = place.backup(100);
    place.lose();
    let refused = |path: &Path, passphrase: &str| {
        let error = panel::open(path, &words(passphrase)).unwrap_err();
        assert!(!place.data().exists());
        error
    };
    assert!(matches!(
        refused(&made.path, "another passphrase"),
        Error::Closed(_)
    ));
    let mut bytes = std::fs::read(&made.path).unwrap();
    *bytes.last_mut().unwrap() ^= 1;
    let changed = place.elsewhere().join("changed");
    std::fs::write(&changed, &bytes).unwrap();
    assert!(matches!(refused(&changed, PASSPHRASE), Error::Closed(_)));
    std::fs::write(&changed, "something else").unwrap();
    assert!(matches!(refused(&changed, PASSPHRASE), Error::Other(_)));
}

#[test]
fn a_restore_writes_over_nothing_and_leaves_nothing_half_done() {
    let place = Place::new("over");
    let (store, app) = place.panel();
    drop(store);
    let made = place.backup(100);
    let put_back = |data: &Path| {
        panel::open(&made.path, &words(PASSPHRASE))
            .unwrap()
            .put_back(data)
    };
    assert!(matches!(put_back(&place.data()), Err(Error::There(_))));
    // The list names the folders of the apps, so another place is refused, and not left behind.
    let other = place.0.join("other");
    assert!(matches!(put_back(&other), Err(Error::Elsewhere { .. })));
    assert!(!other.exists());
    // A key of somebody is in the way: the files that were written before it go again.
    place.lose();
    Store::make_folder(&place.data()).unwrap();
    let key = place.data().join("secret.key");
    std::fs::write(&key, "mine").unwrap();
    assert!(matches!(put_back(&place.data()), Err(Error::InTheWay(path)) if path == key));
    assert_eq!(std::fs::read_to_string(&key).unwrap(), "mine");
    assert!(!app.exists());
    std::fs::remove_file(&key).unwrap();
    // The log of the database before would change the one that is put back.
    let log = place.data().join("orcargo.db-wal");
    std::fs::write(&log, "old").unwrap();
    assert!(matches!(put_back(&place.data()), Err(Error::InTheWay(path)) if path == log));
    std::fs::remove_file(&log).unwrap();
    put_back(&place.data()).unwrap();
}

#[test]
fn a_backup_that_would_be_worth_nothing_is_not_made() {
    let place = Place::new("worth");
    let make = |to: &Path, passphrase: &str| {
        panel::make(&place.data(), to, &words(passphrase), 100).unwrap_err()
    };
    assert!(matches!(
        make(&place.elsewhere(), PASSPHRASE),
        Error::NoPanel(_)
    ));
    drop(place.panel());
    assert!(matches!(make(&place.elsewhere(), "short"), Error::Short));
    assert!(matches!(make(&place.data(), PASSPHRASE), Error::Inside(_)));
    std::fs::remove_file(place.data().join("secret.key")).unwrap();
    let error = make(&place.elsewhere(), PASSPHRASE).to_string();
    assert!(error.contains("is gone"), "{error}");
    assert_eq!(std::fs::read_dir(place.elsewhere()).unwrap().count(), 0);
}

#[test]
fn the_program_reads_the_passphrase_from_a_file_that_is_private() {
    let place = Place::new("program");
    drop(place.panel());
    let secret = place.0.join("passphrase");
    std::fs::write(&secret, format!("{PASSPHRASE}\n")).unwrap();
    let orcargo = |args: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_orcargo"))
            .args(args)
            .args(["--passphrase-file", "passphrase"])
            .current_dir(&place.0)
            .env("ORCARGO_DATA", place.data())
            .output()
            .unwrap();
        let text = [output.stdout, output.stderr].concat();
        (output.status.success(), String::from_utf8(text).unwrap())
    };
    std::fs::set_permissions(&secret, Permissions::from_mode(0o644)).unwrap();
    let (done, said) = orcargo(&["panel", "backup", "elsewhere"]);
    assert!(!done && said.contains("chmod 600"), "{said}");
    std::fs::set_permissions(&secret, Permissions::from_mode(0o600)).unwrap();
    let (done, said) = orcargo(&["panel", "backup", "elsewhere"]);
    assert!(done && said.contains("1 account, 1 app"), "{said}");
    let file = std::fs::read_dir(place.elsewhere())
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let file = file.to_str().unwrap();
    place.lose();
    let (done, said) = orcargo(&["panel", "restore", file, "--check"]);
    assert!(done && said.contains("Nothing was put back"), "{said}");
    assert!(!place.data().exists());
    let (done, said) = orcargo(&["panel", "restore", file]);
    assert!(done && said.contains("Everybody is signed out"), "{said}");
    assert_eq!(place.count("people"), 1);
}
