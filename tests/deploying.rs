//! `deploy` with real shells, real git and a pretend `ssh` that runs its command on this machine.

#![allow(clippy::unwrap_used, reason = "a panic here is the failure report")]

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use orcargo::config::{self, Stack};
use orcargo::deploy::{DeployError, Plan, Server};
use orcargo::machine::{Local, Machine, Output, RunError};
use orcargo::update::Person;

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

/// A laptop with a repository, and a "server" that is another folder with a quote in its name.
struct World {
    root: PathBuf,
    laptop: Local,
}

impl Drop for World {
    fn drop(&mut self) {
        drop(std::fs::remove_dir_all(&self.root));
    }
}

fn program(path: &Path, text: &str) {
    std::fs::write(path, format!("#!/bin/sh\n{text}\n")).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

impl World {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("orcargo-{name}-{}", std::process::id()));
        drop(std::fs::remove_dir_all(&root));
        let stack = root.join("repo/deployment");
        std::fs::create_dir_all(&stack).unwrap();
        std::fs::create_dir_all(root.join("bin")).unwrap();
        // Leaves the options and the address, as a server would.
        program(
            &root.join("bin/ssh"),
            "while [ \"$1\" != -- ]; do shift; done\nexec sh -c \"$3\"",
        );
        program(&root.join("bin/setsid"), "exec \"$@\"");
        program(&root.join("bin/docker"), "exit 0");
        program(
            &root.join("sent-program"),
            &(PLACE.to_owned() + "[ \"$1\" = --version ] && exit 0\necho \"ran $* with $(cat .env) detached=$ORCARGO_DETACHED\"\n[ ! -e broken ]"),
        );
        std::fs::write(stack.join("compose.yaml"), "one").unwrap();
        std::fs::write(stack.join(".env.example"), "KEY=\n").unwrap();
        std::fs::write(root.join("repo/outside"), "not for the server").unwrap();
        std::fs::write(root.join("repo/.gitignore"), ".env\n").unwrap();
        let git = "git init -q && git add -A && git -c user.name=t -c user.email=t@example.com \
                   commit -qm t && git tag v1.0";
        let done = Command::new("sh")
            .args(["-c", git])
            .current_dir(root.join("repo"))
            .status()
            .unwrap();
        assert!(done.success());
        std::fs::write(stack.join(".env"), "KEY=secret-value").unwrap();
        let laptop = Local::new(stack);
        Self { root, laptop }
    }

    fn server(&self) -> PathBuf {
        self.root.join("it's a server")
    }

    fn on_server(&self, path: &str) -> String {
        std::fs::read_to_string(self.server().join(path)).unwrap_or_default()
    }

    fn stack(&self) -> Stack {
        let path = self.root.join(config::FILE_NAME);
        let folder = self.server();
        std::fs::write(
            &path,
            format!(
                "
version: 1
name: shop
environments:
  production:
    compose_file: compose.yaml
    env_file: .env
    check: {{settings_example: .env.example}}
    server: {{address: shop, folder: \"{}\", tag_prefix: v}}
",
                folder.display()
            ),
        )
        .unwrap();
        let mut stack = config::load(&path, None).unwrap();
        stack.folder = self.root.join("repo/deployment");
        stack
    }

    fn deploy(&self, version: &str, first: bool, person: &mut Someone) -> Result<(), DeployError> {
        let stack = self.stack();
        let sent = self.root.join("sent-program");
        Server::new(&stack, self, None)?.deploy(
            &Plan {
                version: &version.parse().unwrap(),
                first,
                program: Some(&sent),
                approved: None,
                unattended: false,
                despite: None,
            },
            person,
        )
    }
}

impl Machine for World {
    fn step(
        &self,
        line: &str,
        variables: &[(&str, &str)],
        show: &mut dyn FnMut(&str),
    ) -> Result<bool, RunError> {
        assert!(!line.contains("secret-value"), "{line}");
        let path = self.root.join("bin");
        let line = format!("PATH='{}':$PATH; {line}", path.display());
        self.laptop.step(&line, variables, show)
    }
    fn read(&self, path: &Path) -> std::io::Result<String> {
        self.laptop.read(path)
    }
    fn run(&self, program: &str, args: &[&str], limit: Duration) -> Result<Output, RunError> {
        assert_eq!(program, "git", "only the review asks, and it asks git");
        self.laptop.run(program, args, limit)
    }
    fn feed(
        &self,
        program: &str,
        args: &[&str],
        input: &str,
        limit: Duration,
    ) -> Result<Output, RunError> {
        let ["-c", line] = args else {
            unreachable!("only a line for the server is fed")
        };
        assert!(!line.contains("secret-value"), "{line}");
        let line = format!("PATH='{}':$PATH; {line}", self.root.join("bin").display());
        self.laptop.feed(program, &["-c", &line], input, limit)
    }
    fn replace(&self, _: &Path, _: &str) -> std::io::Result<()> {
        unreachable!("deploy changes nothing on the laptop")
    }
    fn create(&self, _: &Path, _: &str) -> std::io::Result<()> {
        unreachable!("only init makes a file")
    }
    fn list(&self, _: &Path) -> std::io::Result<Vec<String>> {
        unreachable!("only init lists a folder")
    }
    fn append(&self, _: &Path, _: &str) -> std::io::Result<()> {
        unreachable!("deploy changes nothing on the laptop")
    }
    fn has_variable(&self, _: &str) -> bool {
        false
    }
    fn locked(&self, _: &Path) -> bool {
        false
    }
    fn wait(&self, _: Duration) {}
    fn exists(&self, _: &Path) -> bool {
        false
    }
    fn port_in_use(&self, _: &str, _: u16) -> bool {
        false
    }
    fn now(&self) -> u64 {
        0
    }
}

struct Someone {
    says_yes: bool,
    saw: String,
}

fn someone(says_yes: bool) -> Someone {
    Someone {
        says_yes,
        saw: String::new(),
    }
}

impl Person for Someone {
    fn show(&mut self, line: &str) {
        self.saw.push_str(line);
        self.saw.push('\n');
    }
    fn agrees(&mut self, question: &str) -> bool {
        self.show(question);
        self.says_yes
    }
}

#[test]
fn a_new_server_gets_the_files_of_the_tag_and_the_settings() {
    let world = World::new("first");
    // What is not in the tag does not go along.
    std::fs::write(world.root.join("repo/deployment/compose.yaml"), "edited").unwrap();
    let mut person = someone(true);
    world.deploy("1.0", true, &mut person).unwrap();
    assert_eq!(world.on_server("compose.yaml"), "one");
    assert_eq!(world.on_server(".env"), "KEY=secret-value");
    let rights = std::fs::metadata(world.server().join(".env")).unwrap();
    assert_eq!(rights.permissions().mode() & 0o777, 0o600);
    assert!(!world.server().join("outside").exists());
    for ran in [
        "ran install 1.0 --env production --yes --release ",
        " with KEY=secret-value detached=1",
    ] {
        assert!(person.saw.contains(ran), "{}", person.saw);
    }
    assert!(!person.saw.contains("orcargo-exit"), "{}", person.saw);
}

#[test]
fn an_update_leaves_the_settings_of_the_server_alone() {
    let world = World::new("update");
    std::fs::create_dir_all(world.server()).unwrap();
    std::fs::write(world.server().join(".env"), "KEY=its-own").unwrap();
    std::fs::write(world.server().join("compose.override.yaml"), "its own").unwrap();
    let mut person = someone(true);
    world.deploy("1.0", false, &mut person).unwrap();
    assert_eq!(world.on_server(".env"), "KEY=its-own");
    assert_eq!(world.on_server("compose.override.yaml"), "its own");
    assert!(person.saw.contains("ran update 1.0"), "{}", person.saw);
}

#[test]
fn deployment_sends_the_commit_reviewed_even_if_the_tag_moves_during_confirmation() {
    struct Retag(PathBuf);
    impl Person for Retag {
        fn show(&mut self, _: &str) {}

        fn agrees(&mut self, _: &str) -> bool {
            assert!(Command::new("git")
                .args(["tag", "-f", "v1.0"])
                .current_dir(&self.0)
                .output()
                .unwrap()
                .status
                .success());
            true
        }
    }

    let world = World::new("reviewed-commit");
    let repo = world.root.join("repo");
    std::fs::write(repo.join("deployment/compose.yaml"), "two").unwrap();
    assert!(Command::new("git")
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.com",
            "commit",
            "-qam",
            "next"
        ])
        .current_dir(&repo)
        .status()
        .unwrap()
        .success());
    let stack = world.stack();
    Server::new(&stack, &world, None)
        .unwrap()
        .deploy(
            &Plan {
                version: &"1.0".parse().unwrap(),
                first: true,
                program: Some(&world.root.join("sent-program")),
                approved: None,
                unattended: false,
                despite: None,
            },
            &mut Retag(repo),
        )
        .unwrap();
    assert_eq!(world.on_server("compose.yaml"), "one");
}

#[test]
fn a_failure_on_the_server_is_a_failure_here_and_can_be_read_again() {
    let world = World::new("failure");
    std::fs::create_dir_all(world.server()).unwrap();
    std::fs::write(world.server().join("broken"), "").unwrap();
    let error = world.deploy("1.0", true, &mut someone(true)).unwrap_err();
    assert!(matches!(error, DeployError::Failed(_)), "{error}");
    let stack = world.stack();
    let mut later = someone(true);
    let error = Server::new(&stack, &world, None)
        .unwrap()
        .follow(&mut later)
        .unwrap_err();
    assert!(matches!(error, DeployError::Failed(_)), "{error}");
    assert!(later.saw.contains("ran install 1.0"), "{}", later.saw);
}

#[test]
fn following_a_fresh_server_says_to_start_the_deployment() {
    let world = World::new("not-deployed");
    let stack = world.stack();
    let server = Server::new(&stack, &world, None).unwrap();
    let mut person = someone(true);
    for folder_exists in [false, true] {
        if folder_exists {
            std::fs::create_dir(world.server()).unwrap();
            std::fs::write(world.server().join("compose.yaml"), "staged").unwrap();
        }
        let error = server.follow(&mut person).unwrap_err();
        assert!(matches!(error, DeployError::NoDeployment { .. }), "{error}");
        assert!(error
            .to_string()
            .contains("orcargo deploy <version> --first"));
    }
    assert!(person.saw.is_empty(), "{}", person.saw);
}

#[test]
fn ssh_failure_is_not_reported_as_a_missing_deployment() {
    let world = World::new("follow-ssh-failure");
    program(
        &world.root.join("bin/ssh"),
        "echo 'Connection refused' >&2\nexit 255",
    );
    let stack = world.stack();
    let mut person = someone(true);
    let error = Server::new(&stack, &world, None)
        .unwrap()
        .follow(&mut person)
        .unwrap_err();
    assert!(matches!(error, DeployError::CannotFollow(_)), "{error}");
    assert!(person.saw.contains("Connection refused"), "{}", person.saw);
}

#[test]
fn nothing_is_sent_without_a_yes_a_tag_or_good_settings() {
    let world = World::new("nothing");
    let refused = world.deploy("1.0", true, &mut someone(false)).unwrap_err();
    assert!(matches!(refused, DeployError::Refused), "{refused}");
    let error = world.deploy("2.0", true, &mut someone(true)).unwrap_err();
    assert!(matches!(error, DeployError::NoTag(_)), "{error}");
    let env = world.root.join("repo/deployment/.env");
    std::fs::write(&env, "KEY=<your key>").unwrap();
    let error = world.deploy("1.0", true, &mut someone(true)).unwrap_err();
    assert!(matches!(error, DeployError::Settings(_)), "{error}");
    assert!(!world.server().exists());
}

#[test]
fn a_running_deploy_is_not_disturbed() {
    let world = World::new("busy");
    let number = "0123456789abcdef0123456789abcdef";
    let deploys = world.server().join(".orcargo/production/deploy");
    std::fs::create_dir_all(deploys.join(number)).unwrap();
    std::fs::write(world.server().join(".env"), "KEY=its-own").unwrap();
    std::fs::write(deploys.join("latest"), number).unwrap();
    // The command of the process names the deployment.
    let mut works = Command::new("sh")
        .args(["-c", "sleep 60; :", number])
        .spawn()
        .unwrap();
    std::fs::write(deploys.join(number).join("pid"), works.id().to_string()).unwrap();
    let result = world.deploy("1.0", false, &mut someone(true));
    works.kill().unwrap();
    works.wait().unwrap();
    let error = result.unwrap_err();
    assert!(error.to_string().contains("still runs there"), "{error}");
    assert_eq!(world.on_server("compose.yaml"), "");
}

#[test]
fn a_terminal_uses_ssh_as_carefully_as_the_panel() {
    let world = World::new("ssh-options");
    let ssh = world.root.join("bin/ssh");
    let real = std::fs::read_to_string(&ssh).unwrap();
    let asked = world.root.join("asked");
    let (first, rest) = real.split_once('\n').unwrap();
    std::fs::write(
        &ssh,
        format!(
            "{first}\nprintf '%s\\n' \"$*\" >> '{}'\n{rest}",
            asked.display()
        ),
    )
    .unwrap();
    world.deploy("1.0", true, &mut someone(true)).unwrap();
    let asked = std::fs::read_to_string(asked).unwrap();
    let calls: Vec<_> = asked
        .lines()
        .filter(|line| line.starts_with("-o "))
        .collect();
    assert!(calls.len() > 1, "{asked}");
    for call in calls {
        for option in [
            "StrictHostKeyChecking=ask",
            "ForwardAgent=no",
            "ForwardX11=no",
            "ClearAllForwardings=yes",
            "ControlMaster=no",
            "ControlPath=none",
        ] {
            assert!(call.contains(option), "{option}: {call}");
        }
        // A person at a terminal may still type the password of a key.
        assert!(!call.contains("BatchMode"), "{call}");
    }
}

#[test]
fn an_address_cannot_be_an_option_of_ssh() {
    let world = World::new("address");
    let stack = world.stack();
    for address in ["-oProxyCommand=x", "a b", ""] {
        assert!(matches!(
            Server::new(&stack, &world, Some(address)),
            Err(DeployError::Address(_))
        ));
    }
}
