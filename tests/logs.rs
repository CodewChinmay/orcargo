//! `orcargo logs`: the program itself, with a pretend `docker` that answers from files, and a pretend `ssh`
//! that runs its command on this machine.

#![allow(clippy::unwrap_used, reason = "a panic here is the failure report")]

use std::io::{BufRead as _, BufReader, Write as _};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::mpsc;
use std::time::Duration;

const REAL: &str = env!("CARGO_BIN_EXE_orcargo");

/// Gives the lines of `logs/<container>` with the options of Docker, and writes down how it was asked.
const DOCKER: &str = r#"
case "$*" in
  *"ps -a"*) cat "$TOP/containers"; exit ;;
esac
[ "$1" = logs ] || exit 1
echo "$*" >> "$TOP/asked"
[ -e "$TOP/down" ] && { echo "Cannot connect, tried horse-battery" >&2; exit 1; }
shift; tail=all; since=
while [ $# -gt 1 ]; do
  case "$1" in --tail) tail=$2; shift ;; --since) since=$2; shift ;; esac
  shift
done
# Every time in the files is one of 2026, and an asked number of seconds means from that second on.
case "$since" in ""|2026*) ;; *) since=$(cat "$TOP/second.$since" 2>/dev/null || echo 2026) ;; esac
awk -v since="$since" '$1 >= since' "$TOP/logs/$1" | tail -n "$tail"
"#;

struct World(PathBuf);

impl Drop for World {
    fn drop(&mut self) {
        drop(std::fs::remove_dir_all(&self.0));
    }
}

fn program(path: &Path, text: &str) {
    std::fs::write(path, format!("#!/bin/sh\n{text}\n")).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8(bytes.to_vec()).unwrap()
}

impl World {
    /// A laptop folder and a server folder with the same stack: `web`, and `worker` with two containers.
    fn new(name: &str) -> Self {
        let world =
            Self(std::env::temp_dir().join(format!("orcargo-logs-{name}-{}", std::process::id())));
        let top = &world.0;
        for folder in ["bin", "logs", "laptop", "server"] {
            std::fs::create_dir_all(top.join(folder)).unwrap();
        }
        let settings = format!(
            "version: 1
name: shop
environments:
  production:
    compose_file: compose.yaml
    env_file: .env
    server: {{address: shop-production, folder: {}}}
",
            top.join("server").display()
        );
        for folder in ["laptop", "server"] {
            let at = top.join(folder);
            std::fs::write(at.join("orcargo.yaml"), &settings).unwrap();
            std::fs::write(at.join("compose.yaml"), "services: {}\n").unwrap();
        }
        // Only the server knows the secret.
        std::fs::write(top.join("laptop/.env"), "").unwrap();
        std::fs::write(top.join("server/.env"), "DB_PASSWORD=horse-battery\n").unwrap();
        program(&top.join("bin/docker"), DOCKER);
        program(
            &top.join("bin/ssh"),
            "while [ \"$1\" != -- ]; do shift; done\nexec sh -c \"$3\"",
        );
        world.containers(&[
            ("web", "web-1"),
            ("worker", "worker-1"),
            ("worker", "worker-2"),
        ]);
        world.wrote(
            "web-1",
            "01 GET /\n03 login with horse-battery\n05 Error: no answer\n07 GET /cart\n09 GET /done\n",
        );
        world.wrote("worker-1", "02 job 1\n06 job 2\n");
        world.wrote("worker-2", "04 job 3\n");
        world
    }

    fn containers(&self, all: &[(&str, &str)]) {
        let lines: Vec<_> = all
            .iter()
            .map(|(service, name)| {
                format!(
                    r#"{{"ID":"id-{name}","Name":"{name}","Service":"{service}","State":"running"}}"#
                )
            })
            .collect();
        // In one move, as a reader may look at any time.
        std::fs::write(self.0.join("containers.new"), lines.join("\n")).unwrap();
        std::fs::rename(self.0.join("containers.new"), self.0.join("containers")).unwrap();
    }

    /// Adds lines, each with its second in front.
    fn wrote(&self, container: &str, lines: &str) {
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(self.0.join("logs").join(container))
            .unwrap();
        for line in lines.lines() {
            let (second, text) = line.split_once(' ').unwrap();
            writeln!(file, "2026-12-29T10:00:{second}.000000000Z {text}").unwrap();
        }
    }

    fn command(&self, folder: &str, args: &[&str]) -> Command {
        let path = std::env::var("PATH").unwrap();
        let mut command = Command::new(REAL);
        command
            .arg("logs")
            .args(args)
            .current_dir(self.0.join(folder))
            .env("TOP", &self.0)
            .env("PATH", format!("{}:{path}", self.0.join("bin").display()))
            .env("ORCARGO_DATA", self.0.join("data"));
        command
    }

    fn logs(&self, folder: &str, args: &[&str]) -> Output {
        self.command(folder, args).output().unwrap()
    }

    /// The lines that are shown on the server itself, without their day.
    fn shown(&self, args: &[&str]) -> Vec<String> {
        let output = self.logs("server", args);
        assert!(output.status.success(), "{}", text(&output.stderr));
        text(&output.stdout)
            .lines()
            .map(|line| line.trim_start_matches("2026-12-29 10:00:").to_owned())
            .collect()
    }

    /// Gives the server an Orcargo that runs, and can be stopped by a file.
    fn with_program(&self, text: &str) {
        let folder = self.0.join("server/.orcargo");
        std::fs::create_dir_all(&folder).unwrap();
        program(&folder.join("orcargo"), text);
    }

    fn asked(&self) -> String {
        std::fs::read_to_string(self.0.join("asked")).unwrap()
    }
}

#[test]
fn all_services_stand_in_the_order_of_time_without_a_secret() {
    let world = World::new("order");
    assert_eq!(
        world.shown(&[]),
        [
            "01+00  web       GET /",
            "02+00  worker-1  job 1",
            "03+00  web       login with [hidden]",
            "04+00  worker-2  job 3",
            "05+00  web       Error: no answer",
            "06+00  worker-1  job 2",
            "07+00  web       GET /cart",
            "09+00  web       GET /done",
        ]
    );
    assert!(world.asked().contains("--tail 200 web-1"));
    assert_eq!(world.shown(&["web", "-n", "1"]), ["09+00  web  GET /done"]);
    assert_eq!(world.shown(&["worker"]).len(), 3);
}

#[test]
fn a_match_is_found_with_its_neighbours_of_the_same_container() {
    let world = World::new("find");
    assert_eq!(
        world.shown(&["--find", "ERROR"]),
        ["05+00  web  Error: no answer"]
    );
    assert_eq!(world.shown(&["--find", "job 3"]), ["04+00  worker  job 3"]);
    assert_eq!(
        world.shown(&["--find", "/", "--around", "1", "web"]),
        [
            "01+00  web  GET /",
            "03+00  web  login with [hidden]",
            "05+00  web  Error: no answer",
            "07+00  web  GET /cart",
            "09+00  web  GET /done",
        ]
    );
    world.wrote("web-1", "11 a\n13 b\n15 Error again\n");
    assert_eq!(
        world.shown(&["--find", "error", "--around", "1"]),
        [
            "03+00  web  login with [hidden]",
            "05+00  web  Error: no answer",
            "07+00  web  GET /cart",
            "--",
            "13+00  web  b",
            "15+00  web  Error again",
        ]
    );
    // The value itself cannot be found out by looking for it.
    let guess = world.logs("server", &["--find", "horse"]);
    assert!(guess.stdout.is_empty() && guess.status.success());
    assert!(text(&guess.stderr).contains("no line"));
}

#[test]
fn a_time_can_be_the_last_update() {
    let world = World::new("since");
    let none = world.logs("server", &["--since", "update"]);
    assert_eq!(none.status.code(), Some(2));
    assert!(text(&none.stderr).contains("no update of this stack is written down"));
    let state = world.0.join("server/.orcargo/production");
    std::fs::create_dir_all(&state).unwrap();
    std::fs::write(
        state.join("history.jsonl"),
        r#"{"event":"started","time":1798538406,"kind":"update","from":"1.0","to":"1.1","first":1798538406,"before":null}
"#,
    )
    .unwrap();
    std::fs::write(world.0.join("second.1798538406"), "2026-12-29T10:00:06").unwrap();
    assert_eq!(world.shown(&["--since", "update"]).len(), 3);
    assert!(world.asked().contains("--tail 10000 --since 1798538406"));
    world.shown(&["--since", "15m"]);
    for wrong in ["yesterday", "15", "-5m"] {
        let output = world.logs("server", &[&format!("--since={wrong}")]);
        assert_eq!(output.status.code(), Some(2), "{wrong}");
    }
}

#[test]
fn what_cannot_be_read_is_said() {
    let world = World::new("wrong");
    let output = world.logs("server", &["wbe"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(text(&output.stderr).contains("no container of `wbe`; there are: web, worker"));
    std::fs::write(world.0.join("down"), "").unwrap();
    let output = world.logs("server", &[]);
    assert_eq!(output.status.code(), Some(2));
    let said = text(&output.stderr);
    assert!(said.contains("Cannot connect, tried [hidden]"), "{said}");
    std::fs::remove_file(world.0.join("server/.env")).unwrap();
    // Without the settings nothing could be hidden, so nothing is shown.
    std::fs::remove_file(world.0.join("down")).unwrap();
    let output = world.logs("server", &[]);
    assert!(output.stdout.is_empty() && !output.status.success());
}

#[test]
fn a_program_gets_one_object_for_each_line() {
    let world = World::new("json");
    let output = world.logs("server", &["--json", "--find", "login"]);
    let line: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        line,
        serde_json::json!({
            "format": 1, "time": "2026-12-29T10:00:03.000000000Z", "service": "web",
            "container": "web-1", "text": "login with [hidden]",
        })
    );
}

/// A log that is followed, and its lines as they come.
struct Following(Child, mpsc::Receiver<String>);

impl Following {
    fn new(mut command: Command) -> Self {
        let mut child = command
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let out = BufReader::new(child.stdout.take().unwrap());
        let (sender, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in out.lines().map_while(Result::ok) {
                if sender.send(line).is_err() {
                    return;
                }
            }
        });
        Self(child, lines)
    }

    /// The words of the next lines.
    fn next(&self, number: usize) -> Vec<String> {
        (0..number)
            .map(|_| {
                let line = self.1.recv_timeout(Duration::from_secs(20)).unwrap();
                line.splitn(3, "  ").last().unwrap().trim().to_owned()
            })
            .collect()
    }
}

impl Drop for Following {
    fn drop(&mut self) {
        drop(self.0.kill());
        drop(self.0.wait());
    }
}

#[test]
fn following_tells_each_line_once_and_goes_on_with_a_new_container() {
    let world = World::new("follow");
    for (folder, more) in [("server", None), ("laptop", Some("--server"))] {
        world.with_program(&format!("exec '{REAL}' \"$@\""));
        world.containers(&[("web", "web-1")]);
        std::fs::remove_file(world.0.join("logs/web-1")).unwrap();
        world.wrote("web-1", "01 old\n02 a\n03 b\n");
        let mut args = vec!["--follow", "-n", "2"];
        args.extend(more);
        let following = Following::new(world.command(folder, &args));
        assert_eq!(following.next(2), ["a", "b"]);
        // One more in the same moment as the last one, and more than the number that was asked for.
        world.wrote("web-1", "03 c\n04 d\n05 horse-battery\n06 e\n");
        assert_eq!(following.next(4), ["c", "d", "[hidden]", "e"]);
        std::fs::write(world.0.join("logs/web-2"), "").unwrap();
        world.wrote("web-2", "07 the new version\n");
        world.containers(&[("web", "web-2")]);
        assert_eq!(following.next(1), ["the new version"]);
        assert!(following.1.recv_timeout(Duration::from_secs(5)).is_err());
    }
}

#[test]
fn a_laptop_reads_the_logs_of_the_server_and_only_the_server_knows_what_to_hide() {
    let world = World::new("server");
    world.with_program(&format!("exec '{REAL}' \"$@\""));
    let here = world.logs("server", &["--find", "job 1", "--around", "1", "worker"]);
    let there = world.logs(
        "laptop",
        &["--server", "--find", "job 1", "--around", "1", "worker"],
    );
    assert!(there.status.success(), "{}", text(&there.stderr));
    assert_eq!(text(&there.stdout), text(&here.stdout));
    let all = text(&world.logs("laptop", &["--server"]).stdout);
    assert!(all.contains("login with [hidden]"), "{all}");

    // Words are words there too.
    let output = world.logs("laptop", &["--server", "--find", "$(touch made); 'x"]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    assert!(!world.0.join("server/made").exists());

    let wrong = world.logs("laptop", &["--server", "wbe"]);
    assert_eq!(wrong.status.code(), Some(2));
    assert!(text(&wrong.stderr).contains("there are: web, worker"));

    world.with_program("echo \"error: unrecognized subcommand 'logs'\" >&2; exit 2");
    let old = world.logs("laptop", &["--server"]);
    assert_eq!(old.status.code(), Some(2));
    assert!(text(&old.stderr).contains("the Orcargo on the server is older"));

    std::fs::remove_file(world.0.join("server/orcargo.yaml")).unwrap();
    let empty = world.logs("laptop", &["--server"]);
    assert_eq!(empty.status.code(), Some(2));
    assert!(text(&empty.stderr).contains("nothing is deployed in"));
}
