use std::fmt::Write as _;
use std::os::unix::fs::MetadataExt as _;

use super::*;

const ONE: &str = "11111111111111111111111111111111";
const TWO: &str = "22222222222222222222222222222222";
const THREE: &str = "33333333333333333333333333333333";
const SETTINGS: &str =
    "version: 1\nname: shop\nenvironments: {production: {compose_file: compose.yaml, env_file: ./.env}}\n";

struct Server(PathBuf);

impl Drop for Server {
    fn drop(&mut self) {
        drop(fs::remove_dir_all(&self.0));
    }
}

fn id(text: &str) -> DeploymentId {
    text.to_owned().try_into().unwrap()
}

impl Server {
    fn new(test: &str) -> Self {
        let name = format!("orcargo-files-{test}-{}", std::process::id());
        let path = std::env::temp_dir().join(name);
        drop(fs::remove_dir_all(&path));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn put(&self, path: &str, text: &str) {
        let path = self.0.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn sent(&self, number: &str, files: &[(&str, &str)]) -> Incoming {
        let folder = format!(".orcargo/production/deploy/{number}/files");
        self.put(&format!("{folder}/orcargo.yaml"), SETTINGS);
        for (path, text) in files {
            self.put(&format!("{folder}/{path}"), text);
        }
        Incoming::new(&self.0, "production", id(number))
    }

    fn place(&self, number: &str, files: &[(&str, &str)], unfinished: Option<&str>) -> Stack {
        let incoming = self.sent(number, files);
        let stack = incoming.stack().unwrap();
        incoming.place(&stack, unfinished.map(id).as_ref()).unwrap();
        stack
    }

    fn began(&self, number: &str) {
        let line = format!(
            r#"{{"event":"started","time":1,"kind":"update","from":"1.0","to":"1.1","first":1,"before":null,"files":"{number}"}}"#
        );
        self.put(".orcargo/production/history.jsonl", &line);
    }

    /// The live files with their text, without the settings file.
    fn live(&self) -> String {
        let mut said = String::new();
        for path in files_below(&self.0).unwrap() {
            if !path.starts_with(OWN) && path != config::FILE_NAME {
                let text = fs::read_to_string(self.0.join(&path)).unwrap_or_default();
                write!(said, "{path}={text} ").unwrap();
            }
        }
        said
    }
}

#[test]
fn a_switch_is_undone_until_its_change_began_and_then_leads_back() {
    let server = Server::new("switch");
    server.put(".env", "its own");
    server.put("data/kept", "by the app");
    server.put("compose.yaml", "edited by hand");
    let stack = server.place(ONE, &[("compose.yaml", "one"), ("extra", "one")], None);
    server.began(ONE);
    assert_eq!(recover(&stack).unwrap(), Recovered::Settled);
    let one = ".env=its own compose.yaml=one data/kept=by the app extra=one ";
    assert_eq!(server.live(), one);

    // The second one brings a file more and leaves one out. Nothing began, so it goes again.
    let two = [("compose.yaml", "two"), ("new/deep", "two"), (".env", "no")];
    server.place(TWO, &two, None);
    let placed = ".env=its own compose.yaml=two data/kept=by the app new/deep=two ";
    assert_eq!(server.live(), placed);
    assert_eq!(recover(&stack).unwrap(), Recovered::Undone);
    assert_eq!(server.live(), one);
    assert_eq!(recover(&stack).unwrap(), Recovered::Nothing);
    // What the first one kept is still there.
    check(&stack, &id(ONE)).unwrap();

    server.place(TWO, &two, None);
    server.began(TWO);
    recover(&stack).unwrap();
    assert!(check(&stack, &id(ONE)).is_err());
    for _ in 0..2 {
        put_back(&stack, &id(TWO)).unwrap();
        assert_eq!(server.live(), one);
    }
    // The names that count as sent came back too, so the next release removes the right files.
    server.place(THREE, &[("compose.yaml", "three")], None);
    assert!(!server.live().contains("extra"), "{}", server.live());
}

#[test]
fn a_second_try_leads_back_to_the_version_before_the_first() {
    let server = Server::new("again");
    server.put("compose.yaml", "good");
    server.put("later", "good");
    let stack = server.place(ONE, &[("compose.yaml", "one"), ("added", "one")], None);
    server.began(ONE);
    recover(&stack).unwrap();

    // Undone, the files of the first try are there: the change that it began is not finished.
    let two = [("compose.yaml", "two"), ("later", "two")];
    server.place(TWO, &two, Some(ONE));
    assert_eq!(server.live(), "compose.yaml=two later=two ");
    assert_eq!(recover(&stack).unwrap(), Recovered::Undone);
    assert_eq!(server.live(), "added=one compose.yaml=one later=good ");

    server.place(TWO, &two, Some(ONE));
    server.began(TWO);
    recover(&stack).unwrap();
    put_back(&stack, &id(TWO)).unwrap();
    assert_eq!(server.live(), "compose.yaml=good later=good ");
}

#[test]
fn a_file_and_a_folder_can_change_places() {
    let server = Server::new("kinds");
    server.place(ONE, &[("conf", "file"), ("dir/a", "a")], None);
    server.began(ONE);
    let stack = server.place(TWO, &[("conf/a", "a"), ("dir", "file")], None);
    assert_eq!(server.live(), "conf/a=a dir=file ");
    assert_eq!(recover(&stack).unwrap(), Recovered::Undone);
    assert_eq!(server.live(), "conf=file dir/a=a ");

    // A folder with files that nobody sent is not removed, and the switch goes back.
    server.put("dir/own", "own");
    let incoming = server.sent(THREE, &[("conf", "new"), ("dir", "file")]);
    assert!(incoming.place(&stack, None).is_err());
    assert_eq!(recover(&stack).unwrap(), Recovered::Undone);
    assert_eq!(server.live(), "conf=file dir/a=a dir/own=own ");
}

#[test]
fn the_same_file_is_not_replaced_and_rights_and_links_go_along() {
    let server = Server::new("rights");
    server.put("same", "same");
    let number = |path: &str| fs::metadata(server.0.join(path)).unwrap().ino();
    let before = number("same");
    let incoming = server.sent(ONE, &[("same", "same"), ("run.sh", "x")]);
    let arrived = incoming.arrived().join("files");
    fs::set_permissions(arrived.join("run.sh"), Permissions::from_mode(0o755)).unwrap();
    symlink("same", arrived.join("link")).unwrap();
    let stack = incoming.stack().unwrap();
    incoming.place(&stack, None).unwrap();
    assert_eq!(number("same"), before);
    let rights = fs::metadata(server.0.join("run.sh")).unwrap().permissions();
    assert_eq!(rights.mode() & 0o777, 0o755);
    assert_eq!(
        fs::read_link(server.0.join("link")).unwrap(),
        Path::new("same")
    );
    recover(&stack).unwrap();
    assert_eq!(server.live(), "same=same ");
}

#[test]
fn an_env_file_comes_once_and_only_its_owner_reads_it() {
    let server = Server::new("env");
    let incoming = server.sent(ONE, &[("compose.yaml", "one")]);
    server.put(&format!(".orcargo/production/deploy/{ONE}/env"), "KEY=x");
    let stack = incoming.stack().unwrap();
    incoming.place(&stack, None).unwrap();
    let rights = fs::metadata(server.0.join(".env")).unwrap().permissions();
    assert_eq!(rights.mode() & 0o777, 0o600);
    recover(&stack).unwrap();
    assert_eq!(server.live(), "");
    incoming.place(&stack, None).unwrap();
    server.began(ONE);
    recover(&stack).unwrap();
    // Going back leaves it: the version before needs one as well.
    put_back(&stack, &id(ONE)).unwrap();
    assert_eq!(server.live(), ".env=KEY=x ");
}

#[test]
fn a_release_brings_no_files_of_orcargo_itself() {
    let server = Server::new("own");
    let incoming = server.sent(ONE, &[(".orcargo/production/history.jsonl", "no")]);
    let error = incoming.place(&incoming.stack().unwrap(), None);
    assert!(matches!(error, Err(FilesError::Release(_))));
    assert_eq!(server.live(), "");
}

#[test]
fn what_a_link_leads_to_is_neither_read_nor_changed() {
    for text in ["same", "other"] {
        let server = Server::new(&format!("link-{text}"));
        let outside = Server::new(&format!("outside-{text}"));
        outside.put("a", "same");
        let incoming = server.sent(ONE, &[]);
        symlink(&outside.0, incoming.arrived().join("files/conf")).unwrap();
        let stack = incoming.stack().unwrap();
        incoming.place(&stack, None).unwrap();
        server.began(ONE);
        recover(&stack).unwrap();
        assert!(server.0.join("conf").is_symlink());

        for _ in 0..2 {
            server.place(TWO, &[("conf/a", text)], None);
            assert_eq!(server.live(), format!("conf/a={text} "));
            assert_eq!(recover(&stack).unwrap(), Recovered::Undone);
            assert!(server.0.join("conf").is_symlink());
        }
        server.place(TWO, &[("conf/a", text)], None);
        server.began(TWO);
        recover(&stack).unwrap();
        for _ in 0..2 {
            put_back(&stack, &id(TWO)).unwrap();
            assert!(server.0.join("conf").is_symlink());
            assert_eq!(fs::read_to_string(outside.0.join("a")).unwrap(), "same");
        }
    }
}

#[test]
fn files_are_not_taken_from_under_a_change_that_came_later() {
    let server = Server::new("later");
    server.put("compose.yaml", "old");
    let stack = server.place(ONE, &[("compose.yaml", "one")], None);
    // An Orcargo that knows nothing of the open switch.
    server.put(
        ".orcargo/production/history.jsonl",
        r#"{"event":"started","time":1,"kind":"update","from":"1.0","to":"1.1","first":1,"before":null}"#,
    );
    assert_eq!(recover(&stack).unwrap(), Recovered::Settled);
    assert_eq!(server.live(), "compose.yaml=one ");
    assert_eq!(recover(&stack).unwrap(), Recovered::Nothing);
}

#[test]
fn what_the_server_made_itself_stops_no_release() {
    let server = Server::new("own-things");
    server.place(ONE, &[("mounted", "one")], None);
    server.began(ONE);
    fs::remove_file(server.0.join("mounted")).unwrap();
    server.put("mounted/inside", "of docker");
    symlink("/nowhere/env", server.0.join(".env")).unwrap();
    server.put(&format!(".orcargo/production/deploy/{TWO}/env"), "KEY=x");
    // Another release is still arriving, and none was the latest yet.
    server.sent(THREE, &[]);
    let incoming = server.sent(TWO, &[("new", "two")]);
    incoming.announce().unwrap();
    assert!(server.sent(THREE, &[]).arrived().exists());
    let stack = incoming.stack().unwrap();
    recover(&stack).unwrap();
    incoming.place(&stack, None).unwrap();
    assert!(server.0.join("mounted/inside").exists());
    recover(&stack).unwrap();
    assert!(server.0.join(".env").is_symlink());
}
