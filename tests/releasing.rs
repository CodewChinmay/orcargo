//! A release changes a server as a whole or not at all: the program itself on both sides, real shells and
//! real git, a pretend `ssh` that runs its command here, and a pretend `docker` that remembers what runs.

#![allow(clippy::unwrap_used, reason = "a panic here is the failure report")]

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const STALE: &str = "0123456789abcdef0123456789abcdef";
const REAL: &str = env!("CARGO_BIN_EXE_orcargo");

/// Runs the version that the env file named at the last `up`. A Compose file with `broken` is refused.
const DOCKER: &str = r#"
file=; env=; last=
for word in "$@"; do
  case $last in -f) [ -n "$file" ] || file=$word ;; --env-file) env=$word ;; esac
  last=$word
done
version=$(sed -n 's/^SHOP_VERSION=//p' "$env" 2>/dev/null)
case "$*" in
  "info --format {{json .}}") echo '{"ServerVersion":"29","MemTotal":8000000000}' ;;
  "compose version"|info) ;;
  "ps "*|"inspect "*) exit 1 ;;
  compose*" ps "*json*)
    runs=$(cat "$state/runs" 2>/dev/null)
    [ -z "$runs" ] || printf '{"Name":"shop-app-1","Service":"app","Image":"shop:%s","State":"running","Health":"healthy"}\n' "$runs"
    [ ! -e "$state/worker" ] || echo '{"Name":"shop-worker-1","Service":"worker","Image":"worker","State":"running"}' ;;
  "stop shop-worker-1") ;;
  "rm shop-worker-1") rm "$state/worker" ;;
  compose*"config --format json")
    if grep -q broken "$file"; then echo 'the Compose file is broken' >&2; exit 1; fi
    worker=; if grep -q three "$file"; then worker=',"worker":{"image":"worker"}'; fi
    asks=',"healthcheck":{"test":["CMD","ok"]}'; if grep -q unasked "$file"; then asks=; fi
    printf '{"name":"shop","services":{"app":{"image":"shop:%s"%s}%s}}\n' "$version" "$asks" "$worker" ;;
  compose*" up"*)
    printf '%s' "$version" > "$state/runs"
    if grep -q three "$file"; then : > "$state/worker"; fi
    printf 'up %s with %s\n' "$version" "$(cat "$file")" >> "$state/done" ;;
esac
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

fn said(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned() + &String::from_utf8_lossy(&output.stderr)
}

impl World {
    /// A server where version 1.0.0 runs with files that an older Orcargo sent.
    fn new(name: &str) -> Self {
        let root = Path::new(env!("CARGO_TARGET_TMPDIR"));
        let root = root.join(format!("releasing-{}-{name}", std::process::id()));
        drop(std::fs::remove_dir_all(&root));
        for folder in ["bin", "docker", "repo", "server/.orcargo"] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
        }
        let world = Self(root.canonicalize().unwrap());
        let root = world.0.display();
        program(
            &world.0.join("bin/ssh"),
            &format!(
                "while [ \"$1\" != -- ]; do shift; done
if [ -e '{root}/cut' ]; then case \"$3\" in *release.tar*) head -c 2000 | sh -c \"$3\"; exit; esac; fi
if [ -e '{root}/bound' ]; then export SSH_ORIGINAL_COMMAND=\"$3\"; exec sh -c \"$(sed 's/^command=\"//; s/\",restrict .*//' '{root}/bound')\"; fi
exec sh -c \"$3\""
            ),
        );
        program(&world.0.join("bin/setsid"), "exec \"$@\"");
        let state = format!("state='{root}/docker'");
        program(&world.0.join("bin/docker"), &(state + DOCKER));
        std::fs::copy(REAL, world.0.join("server/.orcargo/orcargo")).unwrap();
        world.put("docker/runs", "1.0.0");
        world.put("server/.env", "SHOP_VERSION=1.0.0\n");
        world.put("server/data", "of the app");

        world.git("git init -q");
        world.write_release("true", "true", "one");
        for (from, to) in [
            ("orcargo.yaml", "orcargo.yaml"),
            ("compose.yaml", "compose.yaml"),
        ] {
            let text = std::fs::read(world.0.join("repo").join(from)).unwrap();
            std::fs::write(world.0.join("server").join(to), text).unwrap();
        }
        world
    }

    fn put(&self, path: &str, text: &str) {
        std::fs::write(self.0.join(path), text).unwrap();
    }

    fn write_release(&self, before: &str, migrate: &str, compose: &str) {
        self.put(
            "repo/orcargo.yaml",
            &format!(
                "version: 1
name: shop
environments:
  production:
    compose_file: compose.yaml
    env_file: .env
    version_setting: SHOP_VERSION
    health: {{wait: 1s}}
    install: [docker compose up]
    update: {{before_migrate: ['{before}'], migrate: ['{migrate}'], after_migrate: ['docker compose -f compose.yaml --env-file .env up']}}
    server: {{address: shop, folder: '{}', tag_prefix: v}}
",
                self.0.join("server").display()
            ),
        );
        self.put("repo/compose.yaml", compose);
    }

    fn git(&self, line: &str) {
        let done = Command::new("sh")
            .args(["-c", line])
            .current_dir(self.0.join("repo"))
            .output()
            .unwrap();
        assert!(done.status.success(), "{done:?}");
    }

    fn tag(&self, version: &str) {
        self.git(&format!(
            "git add -A && git -c user.name=t -c user.email=t@example.com commit -q --allow-empty -m t && git tag -f v{version}"
        ));
    }

    fn run(&self, folder: &str, args: &[&str]) -> Output {
        let path = std::env::var("PATH").unwrap();
        Command::new(REAL)
            .args(args)
            .args(["--env", "production", "--yes"])
            .current_dir(self.0.join(folder))
            .env("PATH", format!("{}:{path}", self.0.join("bin").display()))
            .env("ORCARGO_DATA", self.0.join("data"))
            .output()
            .unwrap()
    }

    fn deploy(&self, version: &str) -> Output {
        self.run("repo", &["deploy", version])
    }

    /// Runs the program with these words and no others.
    fn plain(&self, folder: &str, args: &[&str]) -> Output {
        let path = std::env::var("PATH").unwrap();
        Command::new(REAL)
            .args(args)
            .current_dir(self.0.join(folder))
            .env("PATH", format!("{}:{path}", self.0.join("bin").display()))
            .env("ORCARGO_DATA", self.0.join("data"))
            .output()
            .unwrap()
    }

    fn read(&self, path: &str) -> String {
        std::fs::read_to_string(self.0.join(path)).unwrap_or_default()
    }

    /// Every file that the stack uses, with its text.
    fn live(&self) -> String {
        let listed = Command::new("sh")
            .args([
                "-c",
                "find . -path ./.orcargo/production -prune -o -path ./.orcargo/.gitignore -prune -o -type f -print | sort | while read -r f; do echo \"$f\"; cksum < \"$f\"; done",
            ])
            .current_dir(self.0.join("server"))
            .output()
            .unwrap();
        String::from_utf8(listed.stdout).unwrap()
    }

    fn history(&self) -> String {
        self.read("server/.orcargo/production/history.jsonl")
    }
}

#[test]
fn a_release_that_cannot_begin_leaves_every_file_as_it_was() {
    let world = World::new("nothing");
    let before = world.live();
    let unchanged = |world: &World, output: &Output, why: &str| {
        let said = said(output);
        assert!(!output.status.success(), "{said}");
        assert!(said.contains(why), "{why}: {said}");
        assert_eq!(world.live(), before, "{why}");
        assert_eq!(world.history(), "", "{why}");
        assert_eq!(world.read("docker/runs"), "1.0.0");
        // Nothing of the release waits there any more.
        let left = std::fs::read_dir(world.0.join("server/.orcargo/production/deploy")).unwrap();
        for folder in left {
            assert!(!folder.unwrap().path().join("files").exists(), "{why}");
        }
    };

    // The check finds something in the new files.
    world.write_release("true", "true", "broken");
    world.put("repo/added", "new");
    world.tag("1.1.0");
    unchanged(&world, &world.deploy("1.1.0"), "The files from before");

    // No service says how it is, and that is seen only on the server.
    world.write_release("true", "true", "unasked");
    world.tag("1.1.1");
    let output = world.deploy("1.1.1");
    unchanged(
        &world,
        &output,
        "nothing could show that the application works",
    );

    // A field that only a newer Orcargo knows, so the server must refuse it.
    world.write_release("true", "true", "two");
    let settings = world.read("repo/orcargo.yaml");
    world.put(
        "repo/orcargo.yaml",
        &settings.replace("    install:", "    of_tomorrow: yes\n    install:"),
    );
    world.tag("1.2.0");
    world.put("repo/orcargo.yaml", &settings);
    unchanged(&world, &world.deploy("1.2.0"), "of_tomorrow");

    // The connection breaks while the files are sent, and git fails after a part of them.
    world.tag("1.3.0");
    world.put("cut", "");
    unchanged(&world, &world.deploy("1.3.0"), "not everything arrived");
    std::fs::remove_file(world.0.join("cut")).unwrap();
    program(
        &world.0.join("bin/git"),
        "if [ \"$1\" = archive ]; then printf half; exit 1; fi\nPATH=${PATH#*:}; exec git \"$@\"",
    );
    unchanged(&world, &world.deploy("1.3.0"), "not everything arrived");
    std::fs::remove_file(world.0.join("bin/git")).unwrap();

    // Another change holds the stack.
    let lock = world.0.join("server/.orcargo/production/lock");
    let held = std::fs::File::options()
        .write(true)
        .create(true)
        .truncate(true)
        .open(lock)
        .unwrap();
    held.lock().unwrap();
    program(&world.0.join("bin/flock"), "exit 0");
    unchanged(
        &world,
        &world.deploy("1.3.0"),
        "another orcargo is changing",
    );
}

#[test]
fn a_rollback_uses_the_files_of_the_version_it_goes_to() {
    let world = World::new("back");
    world.put("repo/compose.override.yaml", "of 1.1.0");
    world.write_release("true", "true", "two");
    world.tag("1.1.0");
    // The number of a process that belongs to another program now, as after a restart.
    let stale = world
        .0
        .join("server/.orcargo/production/deploy")
        .join(STALE);
    std::fs::create_dir_all(&stale).unwrap();
    std::fs::write(stale.join("pid"), std::process::id().to_string()).unwrap();
    std::fs::write(stale.with_file_name("latest"), STALE).unwrap();
    let output = world.deploy("1.1.0");
    assert!(output.status.success(), "{}", said(&output));
    let first = world.live();
    assert!(!stale.exists());

    std::fs::remove_file(world.0.join("repo/compose.override.yaml")).unwrap();
    let up = "docker compose -f compose.yaml --env-file .env up";
    world.write_release(up, "false", "three");
    world.put("repo/added", "new");
    world.tag("1.2.0");
    let output = world.deploy("1.2.0");
    assert_eq!(output.status.code(), Some(1), "{}", said(&output));
    assert_eq!(world.read("server/compose.yaml"), "three");
    assert!(world.0.join("server/added").exists());
    // A file that the release no longer has is gone, and what nobody sent stays.
    assert!(!world.0.join("server/compose.override.yaml").exists());
    assert_eq!(world.read("server/data"), "of the app");
    assert!(world.0.join("docker/worker").exists());

    let output = world.run("server", &["rollback", "--database", "keep"]);
    assert!(output.status.success(), "{}", said(&output));
    assert_eq!(world.live(), first);
    // A service that only the newer version has does not go on beside the older one.
    assert!(!world.0.join("docker/worker").exists());
    let done = world.read("docker/done");
    assert!(done.ends_with("up 1.1.0 with two\n"), "{done}");
}

#[test]
fn a_failure_before_the_database_brings_the_old_files_back_with_the_old_version() {
    let world = World::new("restored");
    let before = world.live();
    world.write_release("false", "true", "two");
    world.tag("1.1.0");
    let output = world.deploy("1.1.0");
    assert_eq!(output.status.code(), Some(1), "{}", said(&output));
    assert_eq!(world.live(), before);
    assert_eq!(world.read("docker/done"), "up 1.0.0 with one\n");
    assert!(world.history().contains("\"restored\""));
}

/// The settings of the release in the repository, with these forms of versions.
fn takes(world: &World, forms: &str) -> String {
    let settings = world.read("repo/orcargo.yaml");
    let settings = settings.split("    release:").next().unwrap();
    format!("{settings}    release: {{versions: [{forms}]}}\n")
}

#[test]
fn the_rules_in_force_decide_and_not_those_that_a_release_brings() {
    let world = World::new("rules");
    world.put("server/orcargo.yaml", &takes(&world, "'*.*.*'"));
    let before = world.live();
    // The release says itself that it is good.
    world.write_release("true", "true", "two");
    world.put("repo/orcargo.yaml", &takes(&world, "'*.*.*-rc*'"));
    world.tag("1.1.0-rc1");
    let refused = |output: &Output| {
        let said = said(output);
        assert_eq!(output.status.code(), Some(2), "{said}");
        assert!(
            said.contains("this environment takes only versions like `*.*.*`, and not 1.1.0-rc1"),
            "{said}"
        );
        assert_eq!(
            (world.live(), world.history()),
            (before.clone(), String::new()),
            "{said}"
        );
    };
    let output = world.deploy("1.1.0-rc1");
    refused(&output);
    assert!(said(&output).contains("Nothing was sent"));
    // The server refuses it by itself too, whatever the machine that sends says.
    let sent = world
        .0
        .join("server/.orcargo/production/deploy")
        .join(STALE);
    std::fs::create_dir_all(sent.join("files")).unwrap();
    for name in ["orcargo.yaml", "compose.yaml"] {
        std::fs::copy(
            world.0.join("repo").join(name),
            sent.join("files").join(name),
        )
        .unwrap();
    }
    refused(&world.run("server", &["update", "1.1.0-rc1", "--release", STALE]));

    let output = world.run(
        "repo",
        &[
            "deploy",
            "1.1.0-rc1",
            "--override",
            "the shop is down; it's urgent",
        ],
    );
    assert!(output.status.success(), "{}", said(&output));
    let history = world.history();
    assert!(
        history.contains(r#""reason":"the shop is down; it's urgent""#),
        "{history}"
    );
    let timeline = world.plain("repo", &["history", "--server"]);
    let told = said(&timeline)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    assert!(
        told.contains("It was let through although this environment takes only"),
        "{told}"
    );

    // What the release brought is in force now.
    world.write_release("true", "true", "two");
    world.put("repo/orcargo.yaml", &takes(&world, "'*.*.*-rc*'"));
    world.tag("1.1.0");
    let output = world.deploy("1.1.0");
    assert!(
        said(&output).contains("versions like `*.*.*-rc*`"),
        "{}",
        said(&output)
    );
}

#[test]
fn settings_in_force_that_cannot_be_read_let_nothing_through() {
    let world = World::new("unreadable");
    world.put("server/orcargo.yaml", "version: 1\nof_tomorrow: yes\n");
    world.write_release("true", "true", "two");
    world.tag("1.1.0");
    let output = world.deploy("1.1.0");
    assert!(!output.status.success());
    assert!(
        said(&output).contains("cannot read the rules in force"),
        "{}",
        said(&output)
    );
    assert_eq!(world.history(), "");
    let output = world.run(
        "repo",
        &["deploy", "1.1.0", "--override", "repairs the settings"],
    );
    assert!(output.status.success(), "{}", said(&output));
    assert!(world
        .history()
        .contains("the settings file in force cannot be read"));
}

#[test]
fn a_hold_stops_every_release_and_no_way_back() {
    let world = World::new("hold");
    world.write_release("true", "true", "two");
    world.tag("1.1.0");
    assert!(world.deploy("1.1.0").status.success());
    world.write_release("true", "true", "three");
    world.tag("1.2.0");

    let held = world.plain("repo", &["hold", "--server", "stock count; it's Friday"]);
    assert!(held.status.success(), "{}", said(&held));
    assert!(
        said(&held).contains("Releases are held since"),
        "{}",
        said(&held)
    );
    for output in [
        world.deploy("1.2.0"),
        world.run("server", &["update", "1.2.0"]),
    ] {
        let said = said(&output);
        assert_eq!(output.status.code(), Some(2), "{said}");
        assert!(
            said.contains("releases are held since") && said.contains("stock count; it's Friday"),
            "{said}"
        );
    }
    let asked = world.plain("server", &["hold", "--for", "1.2.0"]);
    assert_eq!(asked.status.code(), Some(1), "{}", said(&asked));
    let status = said(&world.plain("server", &["status"]));
    assert!(
        status.contains("hold") && status.contains("stock count"),
        "{status}"
    );

    let output = world.run("server", &["rollback", "--database", "keep"]);
    assert!(output.status.success(), "{}", said(&output));
    assert_eq!(world.read("docker/runs"), "1.0.0");

    let ended = world.plain("repo", &["hold", "--server", "--end"]);
    assert!(
        said(&ended).contains("Releases are not held"),
        "{}",
        said(&ended)
    );
    let output = world.deploy("1.2.0");
    assert!(output.status.success(), "{}", said(&output));
    let history = said(&world.plain("server", &["history"]));
    assert!(
        history.contains("releases held by") && history.contains("ended"),
        "{history}"
    );
}

#[test]
fn a_bound_key_changes_the_version_and_nothing_else() {
    let world = World::new("key");
    world.tag("1.1.0");
    world.put(
        "server/ci.pub",
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIAABAgMEBQYHCAkKCwwNDg8QERITFBUWFxgZGhscHR4f ann@laptop\n",
    );
    let make = |environment: &str| {
        let words = ["deploy-key", "ci", "ci.pub", "--env", environment];
        world.plain("server", &words)
    };
    assert_eq!(make("staging").status.code(), Some(2));
    let bound = make("production");
    assert!(bound.status.success(), "{}", said(&bound));
    let line = String::from_utf8(bound.stdout).unwrap();
    assert!(line.starts_with("command=\"'/"), "{line}");
    assert!(line.ends_with(" orcargo:ci\n") && line.contains("\",restrict ssh-ed25519 "));
    assert!(!line.contains("ann@laptop"), "{line}");
    world.put("bound", &line);
    let ssh = |command: &str| {
        let ssh = world.0.join("bin/ssh");
        let path = std::env::var("PATH").unwrap();
        Command::new(ssh)
            .args(["--", "shop", command])
            .env("PATH", format!("{}:{path}", world.0.join("bin").display()))
            .env("ORCARGO_DATA", world.0.join("data"))
            .output()
            .unwrap()
    };

    // No shell, no file, no other command, and no way around the rules.
    let before = world.live();
    let ordinary = world.deploy("1.1.0");
    assert!(said(&ordinary).contains("this key opens no shell"));
    let marker = world.0.join("marker");
    for command in [
        format!("touch {}", marker.display()),
        format!("update 1.1.0; touch {}", marker.display()),
        format!("update $(touch {})", marker.display()),
        "update 1.1.0 --override=now".to_owned(),
        "rollback".to_owned(),
        String::new(),
    ] {
        let output = ssh(&command);
        assert_eq!(output.status.code(), Some(2), "{command}");
        assert!(said(&output).contains("this key opens no shell"));
    }
    assert!(!marker.exists());
    assert_eq!((world.live(), world.history()), (before, String::new()));

    // The release has another Compose file than the server.
    world.write_release("true", "true", "two");
    world.tag("1.2.0");
    let by_key = |version: &str| world.run("repo", &["deploy", version, "--version-only"]);
    let refused = by_key("1.2.0");
    assert!(
        said(&refused).contains("is not the one on the server"),
        "{}",
        said(&refused)
    );
    assert_eq!(world.history(), "");

    // A hold counts for a key too.
    let hold = |words: &[&str]| {
        let all = [&["hold"], words, &["--env", "production"]].concat();
        assert!(world.plain("server", &all).status.success());
    };
    hold(&["stock count"]);
    let stopped = by_key("1.1.0");
    assert!(said(&stopped).contains("stock count"), "{}", said(&stopped));
    assert_eq!(stopped.status.code(), Some(1));
    assert_eq!(world.read("docker/runs"), "1.0.0");
    hold(&["--end"]);

    let output = by_key("1.1.0");
    assert!(output.status.success(), "{}", said(&output));
    assert_eq!(world.read("docker/runs"), "1.1.0");
    let history = world.history();
    assert!(history.contains("\"key\":\"ci\""), "{history}");
    assert!(history.contains("\"deployment\":\""), "{history}");

    // Without Orcargo on the other side, as a script would do it.
    let status = ssh("status --json");
    let report: serde_json::Value = serde_json::from_slice(&status.stdout).unwrap();
    assert_eq!(report["environment"], "production");
    let output = ssh("update 1.1.1");
    assert!(output.status.success(), "{}", said(&output));
    assert_eq!(world.read("docker/runs"), "1.1.1");
    let output = world.run("repo", &["deploy", "--follow", "--version-only"]);
    assert!(output.status.success(), "{}", said(&output));
    // Only the last deployment keeps its output.
    let kept = std::fs::read_dir(world.0.join("server/.orcargo/production/deploy")).unwrap();
    let kept = kept.filter(|one| one.as_ref().unwrap().path().is_dir());
    assert_eq!(kept.count(), 1);
}

#[test]
fn a_key_needs_a_proof_that_the_new_version_works() {
    let world = World::new("key-proof");
    world.put("server/compose.yaml", "unasked");
    world.put(
        "server/ci.pub",
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIAABAgMEBQYHCAkKCwwNDg8QERITFBUWFxgZGhscHR4f",
    );
    let words = ["deploy-key", "ci", "ci.pub", "--env", "production"];
    let made = world.plain("server", &words);
    world.put("bound", &String::from_utf8(made.stdout).unwrap());
    world.write_release("true", "true", "unasked");
    world.tag("1.1.0");
    let output = world.run("repo", &["deploy", "1.1.0", "--version-only"]);
    let said = said(&output);
    assert!(!output.status.success(), "{said}");
    assert!(
        said.contains("nothing could show that the application works"),
        "{said}"
    );
    assert_eq!(world.read("docker/runs"), "1.0.0");
}
