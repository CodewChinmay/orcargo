//! The history of deployments on a server and on this machine as one, with real shells, real git, the
//! program itself on both sides and a pretend `ssh` that runs its command on this machine.

#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    reason = "a panic here is the failure report"
)]

use std::io::{Read as _, Write as _};
use std::net::TcpStream;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::Duration;

use orcargo::asker::{Asker, Caller, Role};
use orcargo::config::{self, Stack};
use orcargo::deploy::DeployError;
use orcargo::http::{self, Identity, Unknown};
use orcargo::job::{self, Jobs};
use orcargo::machine::Local;
use orcargo::progress::{ReleaseRef, Stage};
use orcargo::update::Person;
use orcargo::{lock, serve};
use serde_json::{json, Value};

const SECRET: &str = "synthetic-secret-value";
const NUMBER: &str = "0123456789abcdef0123456789abcdef";
const REAL: &str = env!("CARGO_BIN_EXE_orcargo");

/// What the Orcargo on the server does first: the files that arrived get their places.
const PLACE: &str = r#"
case "$*" in *--help) exit 0 ;; esac
case "$*" in *"--release "*)
  all=$*; number=${all#*--release }; number=${number%% *}; deploys=.orcargo/production/deploy
  cp -R "$deploys/$number/files/." .
  [ ! -e "$deploys/$number/env" ] || cp -p "$deploys/$number/env" .env
  [ ! -e "$deploys/$number/program" ] || cp "$deploys/$number/program" .orcargo/orcargo
  echo "$number" > "$deploys/latest" ;;
esac
"#;

/// A laptop with a repository, and a server that is another folder.
struct World(PathBuf);

impl Drop for World {
    fn drop(&mut self) {
        drop(std::fs::remove_dir_all(&self.0));
    }
}

fn mode(path: &Path, mode: u32) {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

fn program(path: &Path, text: &str) {
    std::fs::write(path, format!("#!/bin/sh\n{text}\n")).unwrap();
    mode(path, 0o755);
}

impl World {
    /// Under the folder of the build: a workspace in a shared folder is refused.
    fn new(name: &str) -> Self {
        let build = Path::new(env!("CARGO_TARGET_TMPDIR"));
        let root = build.join(format!("timeline-{}-{name}", std::process::id()));
        drop(std::fs::remove_dir_all(&root));
        for folder in [&root, &root.join("bin"), &root.join("repo")] {
            std::fs::create_dir_all(folder).unwrap();
            mode(folder, 0o755);
        }
        mode(build, 0o755);
        let world = Self(root.canonicalize().unwrap());
        world.programs();
        let settings = format!(
            "version: 1
name: shop
environments:
  production:
    compose_file: compose.yaml
    env_file: .env
    version_setting: SHOP_VERSION
    health: {{command: 'true'}}
    install: [docker compose up -d]
    update: {{before_migrate: ['true'], migrate: ['true'], after_migrate: ['true']}}
    server: {{address: shop-production, folder: {}, tag_prefix: v}}
",
            world.server().display()
        );
        let repo = world.repo();
        std::fs::write(repo.join(config::FILE_NAME), settings).unwrap();
        mode(&repo.join(config::FILE_NAME), 0o644);
        std::fs::write(repo.join("compose.yaml"), "services: {}\n").unwrap();
        std::fs::write(repo.join(".gitignore"), ".env\n").unwrap();
        let git = "git init -q && git add -A && git -c user.name=t -c user.email=t@example.com \
                   commit -qm t && git tag v1.0.0 && git tag v1.1.0";
        let made = Command::new("sh")
            .args(["-c", git])
            .current_dir(&repo)
            .status()
            .unwrap();
        assert!(made.success());
        std::fs::write(repo.join(".env"), format!("PASSWORD={SECRET}\n")).unwrap();
        world
    }

    fn programs(&self) {
        let root = self.0.display();
        let bin = self.0.join("bin");
        // A `down` or `lost` file makes the connection fail, or break off while the log is read.
        program(
            &bin.join("ssh"),
            &format!(
                "all=\"$*\"
[ -e '{root}/down' ] && {{ echo 'Connection refused' >&2; exit 255; }}
case \"$all\" in *' history --env'*)
  case \"$all\" in *BatchMode=yes*StrictHostKeyChecking=yes*) ;; *) echo 'not strict' >&2; exit 9;; esac;;
esac
case \"$all\" in *'orcargo-follow ready'*)
  [ -e '{root}/lost' ] && {{ sleep 1; echo 'orcargo-follow ready'; exit 255; }};;
esac
while [ \"$1\" != -- ]; do shift; done
exec sh -c \"$3\""
            ),
        );
        program(&bin.join("setsid"), "exec \"$@\"");
        program(&bin.join("docker"), "exit 0");
        program(&bin.join("flock"), &format!("[ ! -e '{root}/held' ]"));
        // Writes down what a change writes, and leaves looking to the program itself.
        program(
            &self.0.join("sent-program"),
            &format!(
                "{PLACE}case \"$1\" in --version) exit 0;; history|status) exec '{REAL}' \"$@\";; esac
mkdir -p .orcargo/production; file=.orcargo/production/history.jsonl; now=$(date +%s)
ending=succeeded; [ -e '{root}/broken' ] && ending=failed
printf '{{\"event\":\"started\",\"time\":%s,\"kind\":\"%s\",\"from\":\"%s\",\"to\":\"%s\",\"first\":%s,\"before\":null}}\\n' $now $1 $2 $2 $now >> $file
printf '{{\"event\":\"finished\",\"time\":%s,\"ending\":\"%s\",\"message\":\"\"}}\\n' $now $ending >> $file
echo \"worked on $2\"; [ $ending = succeeded ]"
            ),
        );
    }

    fn repo(&self) -> PathBuf {
        self.0.join("repo")
    }

    fn server(&self) -> PathBuf {
        self.0.join("server")
    }

    fn mark(&self, name: &str) {
        std::fs::write(self.0.join(name), "").unwrap();
    }

    fn path(&self) -> String {
        let inherited = std::env::var("PATH").unwrap();
        format!("{}:{inherited}", self.0.join("bin").display())
    }

    fn run(&self, args: &[&str]) -> Output {
        let output = Command::new(REAL)
            .args(args)
            .args(["--env", "production"])
            .current_dir(self.repo())
            .env("PATH", self.path())
            .env("ORCARGO_DATA", self.0.join("data"))
            .output()
            .unwrap();
        for text in [&output.stdout, &output.stderr] {
            assert!(!String::from_utf8_lossy(text).contains(SECRET));
        }
        output
    }

    fn deploy(&self, version: &str, more: &[&str]) -> Output {
        let sent = self.0.join("sent-program");
        let sent = ["--program", sent.to_str().unwrap()];
        self.run(&[&["deploy", version, "--yes"][..], &sent, more].concat())
    }

    fn timeline(&self) -> (i32, Value) {
        let output = self.run(&["history", "--server", "--json"]);
        let value = serde_json::from_slice(&output.stdout).unwrap_or_else(|_| panic!("{output:?}"));
        (output.status.code().unwrap(), value)
    }

    fn stack(&self) -> Stack {
        config::load(&self.repo().join(config::FILE_NAME), None).unwrap()
    }

    /// Puts a server there that was deployed before, with this history.
    fn deployed(&self, history: &[String]) {
        let state = self.server().join(".orcargo/production");
        std::fs::create_dir_all(&state).unwrap();
        let settings = self.repo().join(config::FILE_NAME);
        std::fs::copy(settings, self.server().join(config::FILE_NAME)).unwrap();
        let sent = self.server().join(".orcargo/orcargo");
        std::fs::copy(self.0.join("sent-program"), sent).unwrap();
        std::fs::write(state.join("history.jsonl"), history.join("\n") + "\n").unwrap();
    }
}

fn text(output: &[u8]) -> String {
    String::from_utf8(output.to_vec()).unwrap()
}

fn update(time: u64, ending: &str, message: &str, number: &str) -> [String; 2] {
    [
        format!(
            r#"{{"event":"started","time":{time},"kind":"update","from":"1.0.0","to":"1.1.0","first":{time},"before":null{number}}}"#
        ),
        format!(
            r#"{{"event":"finished","time":{},"ending":"{ending}","message":"{message}"}}"#,
            time + 9
        ),
    ]
}

/// The kind and the ending of each entry, the ones of the server first.
fn endings(timeline: &Value) -> Vec<(String, String)> {
    let word = |entry: &Value, name: &str| entry[name].as_str().unwrap().to_owned();
    let mut entries = timeline["entries"].as_array().unwrap().clone();
    entries.sort_by_key(|entry| entry["origin"] != "server");
    let both = entries.iter();
    both.map(|entry| (word(entry, "kind"), word(entry, "ending")))
        .collect()
}

fn pair(kind: &str, ending: &str) -> (String, String) {
    (kind.to_owned(), ending.to_owned())
}

#[test]
fn a_deployment_from_a_terminal_is_in_the_history_with_what_the_server_wrote() {
    let world = World::new("terminal");
    // Nothing is there yet, and that is no failure.
    let (code, before) = world.timeline();
    assert_eq!((code, &before["server"]), (0, &json!("absent")));
    assert_eq!(before["entries"], json!([]));

    let output = world.deploy("1.0.0", &["--first"]);
    assert!(output.status.success(), "{output:?}");
    let said = text(&output.stdout);
    assert!(said.starts_with("This is deployment 1\n"), "{said}");
    let (code, timeline) = world.timeline();
    assert_eq!((code, &timeline["server"]), (0, &json!("read")));
    let worked = [pair("install", "succeeded"), pair("deploy", "succeeded")];
    assert_eq!(endings(&timeline), worked);
    assert_eq!(timeline["recovery"]["active"], "1.0.0");
    let entries = timeline["entries"].as_array().unwrap();
    let here = entries.iter().find(|one| one["kind"] == "deploy").unwrap();
    assert_eq!(
        (&here["origin"], &here["job"]),
        (&json!("terminal"), &json!(1))
    );
    assert_eq!(here["by"]["kind"], "terminal");

    // Following an earlier one starts nothing new.
    assert!(world.run(&["deploy", "--follow"]).status.success());
    assert_eq!(world.timeline().1["entries"], timeline["entries"]);
    // The files of the changes are not offered to git.
    let status = Command::new("git")
        .args(["status", "--porcelain"])
        .current_dir(world.repo())
        .output()
        .unwrap();
    assert_eq!(text(&status.stdout), "");
    // The command for this machine still tells only of this machine.
    assert!(!text(&world.run(&["history"]).stdout).contains("1.0.0"));
}

#[test]
fn a_failed_first_start_can_be_tried_again_and_not_taken_back() {
    let world = World::new("first");
    world.mark("broken");
    let output = world.deploy("1.0.0", &["--first"]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let (code, timeline) = world.timeline();
    assert_eq!(code, 1);
    let failed = [pair("install", "failed"), pair("deploy", "failed")];
    assert_eq!(endings(&timeline), failed);
    let recovery = &timeline["recovery"];
    assert_eq!(
        (&recovery["settled"], &recovery["active"]),
        (&json!(false), &Value::Null)
    );
    let options = recovery["options"].as_array().unwrap();
    assert_eq!(options.len(), 1, "{options:?}");
    assert_eq!(options[0]["kind"], "retry_install");
    assert_eq!(options[0]["address"], "shop-production");

    let shown = world.run(&["history", "--server"]);
    assert_eq!(shown.status.code(), Some(1));
    let shown = text(&shown.stdout);
    assert!(!shown.contains('\u{1b}'), "{shown}");
    assert!(shown.lines().all(|line| {
        // Paths are not broken.
        line.chars().count() <= 80 || line.contains(world.server().to_str().unwrap())
    }));
}

#[test]
fn a_lost_connection_is_not_a_failure_and_the_server_says_how_it_ended() {
    let world = World::new("lost");
    world.mark("lost");
    let output = world.deploy("1.0.0", &["--first"]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let (code, timeline) = world.timeline();
    assert_eq!(code, 0);
    let seen = [pair("install", "succeeded"), pair("deploy", "unknown")];
    assert_eq!(endings(&timeline), seen);
    // Without the server there is what was seen here, and no advice.
    world.mark("down");
    let (code, timeline) = world.timeline();
    assert_eq!((code, &timeline["server"]), (2, &json!("unreachable")));
    assert!(timeline["reason"]
        .as_str()
        .unwrap()
        .contains("Connection refused"));
    assert_eq!(endings(&timeline), [pair("deploy", "unknown")]);
    assert_eq!(timeline["recovery"], Value::Null);
}

#[test]
fn an_older_history_is_read_without_a_change_on_the_server() {
    let world = World::new("older");
    let mut lines = update(1_000, "failed", &format!("no way in with {SECRET}"), "").to_vec();
    lines.push(r#"{"event":"started","time":2000,"kind":"update","from":"1.0.0","to":"1.1.0","first":2000,"before":null}"#.to_owned());
    lines.push(r#"{"event":"moon_landed","time":2001}"#.to_owned());
    world.deployed(&lines);
    let files = || {
        let listing = Command::new("sh")
            .args(["-c", "find . -type f -exec cksum {} +"])
            .current_dir(world.server())
            .output()
            .unwrap();
        text(&listing.stdout)
    };
    let before = files();
    let state = world.server().join(".orcargo/production/lock");
    let first = |timeline: &Value| timeline["entries"][0]["ending"].clone();
    // No lock was ever made, so nothing works there.
    assert_eq!(first(&world.timeline().1), "interrupted");
    assert_eq!(files(), before);
    std::fs::write(state, "").unwrap();
    let before = files();
    let (code, timeline) = world.timeline();
    assert_eq!((code, first(&timeline)), (1, json!("interrupted")));
    world.mark("held");
    let (code, timeline) = world.timeline();
    assert_eq!((code, first(&timeline)), (0, json!("running")));
    assert_eq!(timeline["recovery"]["options"], json!([]));
    assert_eq!(files(), before);

    // One that does not know the command.
    program(
        &world.server().join(".orcargo/orcargo"),
        "echo \"error: unrecognized subcommand 'history'\" >&2; exit 2",
    );
    let (code, timeline) = world.timeline();
    assert_eq!((code, &timeline["server"]), (2, &json!("too_old")));
}

#[test]
fn a_file_that_cannot_be_written_stops_no_deployment() {
    let world = World::new("unwritable");
    // A file is where the folder of the changes belongs.
    let state = world.repo().join(".orcargo/production");
    std::fs::create_dir_all(&state).unwrap();
    std::fs::write(state.join("jobs"), "").unwrap();
    let output = world.deploy("1.0.0", &["--first"]);
    assert!(output.status.success(), "{output:?}");
    let said = text(&output.stdout) + &text(&output.stderr);
    assert_eq!(said.matches("cannot be written down").count(), 1, "{said}");
    assert!(!said.contains("This is deployment"), "{said}");
}

#[test]
fn a_running_panel_is_named_without_a_token() {
    let world = World::new("link");
    let data = world.repo().join(".orcargo/panel");
    std::fs::create_dir_all(&data).unwrap();
    mode(&world.repo().join(".orcargo"), 0o755);
    mode(&data, 0o700);
    let panel = lock::panel(&data, 7999).unwrap();
    let output = world.deploy("1.0.0", &["--first"]);
    let said = text(&output.stdout);
    let line = "This is deployment 1 in the panel: http://127.0.0.1:7999/#/environments/production/deploy/1\n";
    assert!(said.starts_with(line), "{said}");
    drop(panel);
}

/// Knows a person for each role, and a key of the owner.
struct Invented;

impl Identity for Invented {
    fn who(&self, bearer: &str) -> Result<Option<Caller>, Unknown> {
        let person = |id, role| {
            let name = bearer.to_owned();
            Caller::new(Asker::Person { id, name }, role)
        };
        Ok(Some(match bearer {
            "viewer" => person(1, Role::Viewer),
            "operator" => person(2, Role::Operator),
            "admin" => person(3, Role::Admin),
            "owner" => person(4, Role::Owner),
            "key" => {
                let (id, name, person_id) = (1, "ci".to_owned(), 4);
                let person = "owner".to_owned();
                let key = Asker::Key {
                    id,
                    name,
                    person_id,
                    person,
                };
                Caller::new(key, Role::Owner)
            }
            _ => return Ok(None),
        }))
    }
}

/// The status of an answer and its body; a `GET` without `body`.
fn ask(port: u16, path: &str, bearer: &str, body: Option<&Value>) -> (u16, String) {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    let wait = Some(Duration::from_secs(30));
    stream.set_read_timeout(wait).unwrap();
    // The others are refused before their body is read, which can cut the connection while it is sent.
    let sent = body.filter(|_| bearer == "owner");
    let sent = sent.map(ToString::to_string).unwrap_or_default();
    let method = if body.is_some() { "POST" } else { "GET" };
    write!(
        stream,
        "{method} /api/v1/{path} HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {bearer}\r\n\
         Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{sent}",
        sent.len()
    )
    .unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).unwrap();
    assert!(!answer.contains(SECRET), "{answer}");
    let (head, body) = answer.split_once("\r\n\r\n").unwrap();
    (
        head.split(' ').nth(1).unwrap().parse().unwrap(),
        body.to_owned(),
    )
}

fn owner(port: u16, path: &str, body: &Value) -> Value {
    let (status, text) = ask(port, path, "owner", Some(body));
    assert_eq!(status, 200, "{path}: {text}");
    serde_json::from_str(&text).unwrap()
}

/// Says yes at the terminal, after looking at the panel.
struct Someone<F>(F);

impl<F: FnMut()> Person for Someone<F> {
    fn show(&mut self, _: &str) {}
    fn agrees(&mut self, _: &str) -> bool {
        (self.0)();
        true
    }
    fn asker(&self) -> Option<Asker> {
        Some(Asker::Terminal {
            user: "ann".to_owned(),
            key: None,
        })
    }
}

fn panel(world: &World) -> u16 {
    // The shells of the panel are started by this process. No other test looks at its own path.
    std::env::set_var("PATH", world.path());
    let data = world.0.join("data");
    drop(orcargo::store::Store::create(&data).unwrap());
    let listener = http::listen(0).unwrap();
    let port = listener.local_addr().unwrap().port();
    let options = serve::Options {
        gateway: None,
        addresses: None,
        data,
        reread: Duration::from_secs(60),
        launch: Box::new(|_, _, _, _| unreachable!("nothing is started on the page")),
        accounts: None,
        apps_every: serve::APPS_EVERY,
        port: serve::Port::Own,
        stopping: Box::new(|| {}),
    };
    let settings = Some(world.repo().join(config::FILE_NAME));
    std::thread::spawn(move || {
        serve::run_workspace(listener, Invented, options, settings, |stack: &Stack| {
            Local::new(stack.folder.clone())
        })
    });
    port
}

#[test]
fn the_panel_follows_a_deployment_of_a_terminal_and_cannot_answer_for_it() {
    let world = World::new("panel");
    let port = panel(&world);
    let stack = world.stack();
    let machine = Local::new(stack.folder.clone());
    let at = json!({"environment": "production"});
    let log = json!({"environment": "production", "id": 1, "after": 0});
    let yes = json!({"environment": "production", "reply": {"job": 1, "question": 1, "yes": true}});

    let mut looked = 0;
    let mut person = Someone(|| {
        looked += 1;
        let seen = owner(port, "workspace/job", &log);
        assert_eq!(seen["running"], true, "{seen}");
        assert_eq!(seen["waiting_in_terminal"], true, "{seen}");
        assert_eq!(seen["origin"], "terminal");
        let (status, why) = ask(port, "workspace/reply", "owner", Some(&yes));
        assert_eq!(status, 409);
        assert!(why.contains("terminal"), "{why}");
        // An answer that something else puts there is never read: this one is a no.
        Jobs::of(&world.stack()).reply(1, 1, false, None).unwrap();
        for bearer in ["viewer", "operator", "admin", "key"] {
            for (path, body) in [
                ("workspace/timeline", &at),
                ("workspace/job", &log),
                ("workspace/reply", &yes),
            ] {
                assert_eq!(
                    ask(port, path, bearer, Some(body)).0,
                    403,
                    "{bearer} {path}"
                );
            }
            let (status, text) = ask(port, "workspace", bearer, None);
            assert_eq!(status, if bearer == "key" { 403 } else { 200 });
            for hidden in [
                "shop-production",
                world.server().to_str().unwrap(),
                "Deploy",
            ] {
                assert!(!text.contains(hidden), "{bearer}: {text}");
            }
        }
        assert_eq!(
            ask(port, "workspace/timeline", "stranger", Some(&at)).0,
            401
        );
    });
    let version = "1.1.0".parse().unwrap();
    let result = job::deploy_in_terminal(&stack, &machine, &mut person, &version, |id, person| {
        assert_eq!(id, Some(1));
        person.stage(Stage::Review);
        person.stage(Stage::Approval);
        assert!(person.agrees("Go on?"));
        person.release(&ReleaseRef {
            version: "1.1.0".parse().unwrap(),
            revision: "0".repeat(40),
            review: "0".repeat(64),
            address: "shop-production".to_owned(),
            folder: world.server().to_string_lossy().into_owned(),
            deployment: NUMBER.to_owned(),
        });
        person.stage(Stage::Send);
        person.stage(Stage::Start);
        person.stage(Stage::Server);
        Err(DeployError::Lost)
    });
    assert!(result.is_err());
    assert_eq!(looked, 1);

    // The server went on, by a clock of its own. An attempt of somebody else stays apart.
    let number = format!(r#","deployment":"{NUMBER}""#);
    let history = [
        update(1_000, "succeeded", "", ""),
        update(2_000, "succeeded", "", &number),
    ];
    world.deployed(&history.concat());
    let timeline = owner(port, "workspace/timeline", &at);
    let entries = timeline["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 2, "{timeline:#}");
    assert_eq!(entries[0]["ending"], "succeeded");
    assert_eq!(
        (&entries[0]["job"], &entries[0]["by"]["user"]),
        (&json!(1), &json!("ann"))
    );
    assert_eq!(
        (&entries[1]["job"], &entries[1]["origin"]),
        (&Value::Null, &json!("server"))
    );

    let (_, text) = ask(port, "workspace", "owner", None);
    let all: Value = serde_json::from_str(&text).unwrap();
    let last = &all["environments"][0]["deployment"];
    assert_eq!(
        (&last["id"], &last["origin"]),
        (&json!(1), &json!("terminal"))
    );
    assert_eq!(last["release"]["deployment"], NUMBER);
    // It is over, so nothing waits.
    assert_eq!(last["waiting_in_terminal"], Value::Null);

    // A line that this Orcargo does not know hides nothing.
    let jobs = world.repo().join(".orcargo/production/jobs/1.jsonl");
    let mut file = std::fs::OpenOptions::new().append(true).open(jobs).unwrap();
    writeln!(file, r#"{{"event":"moon_landed"}}"#).unwrap();
    assert_eq!(owner(port, "workspace/job", &log)["title"], "Deploy 1.1.0");
}
