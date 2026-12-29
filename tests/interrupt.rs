//! Ctrl-C during a change: the program itself, started like from a terminal, and the signal that a terminal
//! sends to it and to everything that it started.

#![allow(clippy::unwrap_used, reason = "a panic here is the failure report")]

use std::fs::Permissions;
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::process::CommandExt as _;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Runs the version that the env file named at the last `up`, which is never seen to be healthy as 1.1.
const DOCKER: &str = r#"#!/bin/sh
case "$*" in
  *"ps -a"*)
    version=$(cat "$TOP/runs")
    health=healthy; [ "$version" = 1.1 ] && { health=starting; : > "$TOP/reached"; }
    echo "{\"Name\":\"app\",\"Service\":\"app\",\"Image\":\"shop:$version\",\"State\":\"running\",\"Health\":\"$health\"}" ;;
  *"config --format"*) echo '{"name":"shop","services":{"app":{}}}' ;;
  *" up"*) sed -n 's/^IMAGE=shop://p' .env > "$TOP/runs" ;;
  info*|*" info "*) echo '{"ServerVersion":"27","MemTotal":1,"DockerRootDir":"/"}' ;;
esac
"#;

/// A step that says when it runs, and goes on until it is stopped.
const LONG: &str = ": > \"$TOP/reached\"; sleep 60";

struct Stack(PathBuf);

impl Drop for Stack {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}

impl Stack {
    fn new(name: &str, before: &str, migrate: &str) -> Self {
        let top =
            std::env::temp_dir().join(format!("orcargo-interrupt-{}-{name}", std::process::id()));
        for folder in ["shop", "bin"] {
            std::fs::create_dir_all(top.join(folder)).unwrap();
        }
        let settings = format!(
            "version: 1
name: shop
environments:
  production:
    compose_file: compose.yaml
    env_file: .env
    version_setting: IMAGE
    confirm: false
    update:
      before_migrate: ['{before}']
      migrate: ['{migrate}']
      after_migrate: ['docker compose up -d']
"
        );
        std::fs::write(top.join("shop/orcargo.yaml"), settings).unwrap();
        std::fs::write(top.join("shop/compose.yaml"), "services: {}\n").unwrap();
        std::fs::write(top.join("shop/.env"), "IMAGE=shop:1.0\n").unwrap();
        std::fs::write(top.join("runs"), "1.0").unwrap();
        std::fs::write(top.join("bin/docker"), DOCKER).unwrap();
        std::fs::set_permissions(top.join("bin/docker"), Permissions::from_mode(0o755)).unwrap();
        Self(top)
    }

    fn command(&self, args: &[&str]) -> Command {
        let path = std::env::var("PATH").unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_orcargo"));
        command
            .args(args)
            .current_dir(self.0.join("shop"))
            .env("PATH", format!("{}:{path}", self.0.join("bin").display()))
            .env("TOP", &self.0)
            .env("HOME", self.0.join("home"))
            .env("ORCARGO_DATA", self.0.join("data"));
        command
    }

    /// Updates, and presses Ctrl-C once the place is reached. Gives the exit code and all that was said.
    fn stopped_update(&self) -> (Option<i32>, String) {
        let child = self
            .command(&["update", "1.1", "--yes"])
            .process_group(0)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let begin = Instant::now();
        while !self.0.join("reached").exists() {
            assert!(begin.elapsed() < Duration::from_secs(30), "never reached");
            std::thread::sleep(Duration::from_millis(20));
        }
        let sent = Command::new("/bin/kill")
            .args(["-INT", "--", &format!("-{}", child.id())])
            .status()
            .unwrap();
        assert!(sent.success());
        let output = child.wait_with_output().unwrap();
        assert!(begin.elapsed() < Duration::from_secs(50), "it went on");
        let text = [output.stdout, output.stderr].concat();
        (output.status.code(), String::from_utf8(text).unwrap())
    }

    fn history(&self) -> String {
        let output = self.command(&["history"]).output().unwrap();
        String::from_utf8(output.stdout).unwrap()
    }

    fn env(&self) -> String {
        std::fs::read_to_string(self.0.join("shop/.env")).unwrap()
    }
}

#[test]
fn before_the_database_the_old_version_runs_again() {
    let stack = Stack::new("before", LONG, "false");
    let (code, said) = stack.stopped_update();
    assert_eq!(code, Some(1), "{said}");
    assert!(said.contains("was stopped with Ctrl-C"), "{said}");
    assert!(
        said.contains("The database was not changed. Version 1.0 runs again."),
        "{said}"
    );
    assert_eq!(stack.env(), "IMAGE=shop:1.0\n");
    assert!(
        !stack.history().contains("interrupted"),
        "{}",
        stack.history()
    );
}

#[test]
fn from_the_migration_on_the_choices_are_said() {
    for (name, migrate) in [("migration", LONG), ("health", "true")] {
        let stack = Stack::new(name, "true", migrate);
        let (code, said) = stack.stopped_update();
        assert_eq!(code, Some(1), "{name}: {said}");
        for part in [
            "stopped with Ctrl-C",
            "The database may have changed",
            "orcargo rollback --database keep",
        ] {
            assert!(said.contains(part), "{name}: {said}");
        }
        assert_eq!(stack.env(), "IMAGE=shop:1.1\n");
        let history = stack.history();
        assert!(history.contains("failed"), "{name}: {history}");
        assert!(history.contains("Ctrl-C"), "{name}: {history}");
    }
}
