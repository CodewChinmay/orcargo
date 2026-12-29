//! The review of a release: what would run is shown first, and an agreement holds for that only. Real
//! shells and real git, a pretend `ssh` that runs its command here, and a pretend `docker`.

#![allow(clippy::unwrap_used, reason = "a panic here is the failure report")]

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use orcargo::config::{self, Stack};
use orcargo::deploy::{DeployError, Plan, Server};
use orcargo::machine::{Local, Machine, Output, RunError};
use orcargo::progress::{Artifact, ReleaseRef, Stage};
use orcargo::release::{Bound, Review};
use orcargo::report::Outcome;
use orcargo::update::Person;

const OLD: &str = "sha256:1111111111111111111111111111111111111111111111111111111111111111";
const NEW: &str = "sha256:2222222222222222222222222222222222222222222222222222222222222222";
const MOVED: &str = "sha256:3333333333333333333333333333333333333333333333333333333333333333";

/// Answers what a review asks, from files in `docker/`, and writes down everything it was asked.
const DOCKER: &str = r#"
printf '%s\n' "$*" >> "$state/calls"
[ -n "$SHOP_VERSION" ] && printf '%s' "$SHOP_VERSION" > "$state/version"
for last in "$@"; do :; done
filled() { sed "s|\${SHOP_VERSION}|$SHOP_VERSION|g; s|\${SHOP_REGISTRY}|secret-value.example|g"; }
case "$*" in
  "compose version"|info) exit 0 ;;
  "version --format"*) cat "$state/platform" ;;
  "buildx version") [ -e "$state/buildx" ] ;;
  "buildx imagetools inspect --format {{json .Manifest}}"*)
    if [ -e "$state/refused" ]; then cat "$state/refused" >&2; exit 1; fi
    printf '{"digest":"%s","manifests":[{"platform":{"os":"linux","architecture":"%s"}}]}\n' "$(cat "$state/digest")" "$(cat "$state/processor")" ;;
  "manifest inspect -v"*)
    if [ -e "$state/refused" ]; then cat "$state/refused" >&2; exit 1; fi
    printf '[{"Descriptor":{"digest":"%s","platform":{"os":"linux","architecture":"arm64"}}}]\n' "$(cat "$state/digest")" ;;
  "inspect --format"*) printf 'app|true|False|sha256:abcd\n' ;;
  "image inspect --format"*) printf '["example/shop@%s"]\n' "$(cat "$state/runs")" ;;
  compose*" ps "*) [ ! -e "$state/runs" ] || printf '%064d\n' 7 ;;
  compose*"--no-interpolate"*)
    if [ -e "$state/old" ]; then echo 'unknown flag: --no-interpolate' >&2; exit 1; fi
    case "$*" in *"-f - "*) cat "$state/target.json" ;; *) cat "$state/current.json" ;; esac ;;
  compose*"--no-env-resolution --services")
    if [ -e "$state/old" ]; then echo 'unknown flag: --no-env-resolution' >&2; exit 1; fi
    if [ -e "$state/needs" ]; then cat "$state/needs" >&2; exit 1; fi
    echo app ;;
  compose*" --services") echo app ;;
  compose*" --images") filled | sed -n 's/.*"image":"\([^"]*\)".*/\1/p' ;;
  compose*"config --format json") filled ;;
esac
"#;

/// The Orcargo on the server. It knows `--expect` and `--release` unless the server says that it is old.
const ORCARGO: &str = r#"
[ "$1" = --version ] && exit 0
case "$*" in
  *"--release "*"--help") [ ! -e "$state/no-release" ]; exit ;;
  *"--help") [ ! -e "$state/no-expect" ]; exit ;;
esac
echo "ran $* named ${#ORCARGO_DEPLOYMENT}"
cat "$state/after" > "$state/runs"
"#;

const SETTINGS: &str = "version: 1
name: shop
environments:
  production:
    compose_file: compose.yaml
    env_file: .env
    version_setting: SHOP_VERSION
    install: [first]
    backup: {max_age: 26h, last_backup_command: last, command: make-one}
    update: {before_migrate: [pull, stop], migrate: [migrate], after_migrate: [start]}
";
const COMPOSE: &str =
    "services: {app: {image: 'example/shop:${SHOP_VERSION}', healthcheck: {test: ok}}}\n";
const DECLARED: &str = r#"{"services":{"app":{"image":"example/shop:${SHOP_VERSION}"}}}"#;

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
        let root =
            std::env::temp_dir().join(format!("orcargo-review-{name}-{}", std::process::id()));
        drop(std::fs::remove_dir_all(&root));
        for folder in ["repo", "bin", "docker", "server/.orcargo/production"] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
        }
        program(
            &root.join("bin/ssh"),
            "while [ \"$1\" != -- ]; do shift; done\nexec sh -c \"$3\"",
        );
        program(&root.join("bin/setsid"), "exec \"$@\"");
        let state = format!("state='{}'\n", root.join("docker").display());
        program(&root.join("bin/docker"), &(state.clone() + DOCKER));
        program(&root.join("server/.orcargo/orcargo"), &(state + ORCARGO));
        let world = Self {
            laptop: Local::new(root.join("repo")),
            root,
        };
        world.put("repo/orcargo.yaml", &world.settings());
        world.put("repo/compose.yaml", COMPOSE);
        world.git("git init -q");
        world.release("v1.2.0");
        world.put("server/compose.yaml", "services: {}");
        world.put(
            "server/.env",
            "SHOP_VERSION=1.1.0\nSHOP_REGISTRY=secret-value.example\nKEY=secret-value\n",
        );
        for (name, text) in [
            ("platform", "linux/arm64"),
            ("processor", "arm64"),
            ("buildx", ""),
            ("digest", NEW),
            ("runs", OLD),
            ("after", NEW),
            ("target.json", DECLARED),
            ("current.json", DECLARED),
        ] {
            world.put(&format!("docker/{name}"), text);
        }
        world
    }

    fn settings(&self) -> String {
        format!(
            "{SETTINGS}    server: {{address: shop, folder: \"{}\", tag_prefix: v}}\n",
            self.root.join("server").display()
        )
    }

    fn put(&self, path: &str, text: &str) {
        std::fs::write(self.root.join(path), text).unwrap();
    }

    fn git(&self, line: &str) {
        let done = Command::new("sh")
            .args(["-c", line])
            .current_dir(self.root.join("repo"))
            .output()
            .unwrap();
        assert!(done.status.success(), "{done:?}");
    }

    fn release(&self, tag: &str) {
        self.git(&format!(
            "git add -A && git -c user.name=t -c user.email=t@example.com commit -q --allow-empty -m t && git tag -f {tag}"
        ));
    }

    fn stack(&self) -> Stack {
        config::load(&self.root.join("repo/orcargo.yaml"), None).unwrap()
    }

    fn review(&self) -> Review {
        let stack = self.stack();
        let server = Server::new(&stack, self, None).unwrap();
        server.review(&"1.2.0".parse().unwrap(), false).unwrap()
    }

    fn deploy(
        &self,
        approved: Option<&str>,
        unattended: bool,
        person: &mut Someone<'_>,
    ) -> Result<(), DeployError> {
        let stack = self.stack();
        Server::new(&stack, self, None)?.deploy(
            &Plan {
                version: &"1.2.0".parse().unwrap(),
                first: false,
                program: None,
                approved,
                unattended,
                despite: None,
            },
            person,
        )
    }

    /// Every file on the server with its text.
    fn server(&self) -> String {
        let listed = Command::new("sh")
            .args([
                "-c",
                "find . -type f | sort | while read -r f; do echo \"$f\"; cat \"$f\"; done",
            ])
            .current_dir(self.root.join("server"))
            .output()
            .unwrap();
        String::from_utf8(listed.stdout).unwrap()
    }

    fn calls(&self) -> String {
        std::fs::read_to_string(self.root.join("docker/calls")).unwrap()
    }

    fn line(&self, line: &str) -> String {
        assert!(!line.contains("secret-value"), "{line}");
        format!("PATH='{}':$PATH; {line}", self.root.join("bin").display())
    }
}

impl Machine for World {
    fn step(
        &self,
        line: &str,
        variables: &[(&str, &str)],
        show: &mut dyn FnMut(&str),
    ) -> Result<bool, RunError> {
        self.laptop.step(&self.line(line), variables, show)
    }
    fn read(&self, path: &Path) -> std::io::Result<String> {
        self.laptop.read(path)
    }
    fn run(&self, program: &str, args: &[&str], limit: Duration) -> Result<Output, RunError> {
        assert_eq!(program, "git");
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
        self.laptop
            .feed(program, &["-c", &self.line(line)], input, limit)
    }
    fn replace(&self, path: &Path, text: &str) -> std::io::Result<()> {
        self.laptop.replace(path, text)
    }
    fn create(&self, _: &Path, _: &str) -> std::io::Result<()> {
        unreachable!("only init makes a file")
    }
    fn create_private(&self, path: &Path, text: &str) -> std::io::Result<()> {
        self.laptop.create_private(path, text)
    }
    fn list(&self, _: &Path) -> std::io::Result<Vec<String>> {
        unreachable!("only init lists a folder")
    }
    fn append(&self, _: &Path, _: &str) -> std::io::Result<()> {
        unreachable!("a deployment writes no history here")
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
        1_800_000_000
    }
}

#[derive(Default)]
struct Someone<'a> {
    saw: String,
    asked: u32,
    stages: Vec<Stage>,
    release: Option<ReleaseRef>,
    artifact: Option<Artifact>,
    /// What happens while the question is open.
    meanwhile: Option<Box<dyn Fn() + 'a>>,
}

impl Person for Someone<'_> {
    fn show(&mut self, line: &str) {
        self.saw.push_str(line);
        self.saw.push('\n');
    }
    fn agrees(&mut self, _: &str) -> bool {
        self.asked += 1;
        if let Some(meanwhile) = &self.meanwhile {
            meanwhile();
        }
        true
    }
    fn stage(&mut self, stage: Stage) {
        self.stages.push(stage);
    }
    fn release(&mut self, release: &ReleaseRef) {
        self.release = Some(release.clone());
    }
    fn artifact(&mut self, seen: Artifact) {
        self.artifact = Some(seen);
    }
}

fn outcome(review: &Review, label: &str) -> Option<Outcome> {
    let found = review.findings.iter().find(|one| one.label == label);
    found.map(|one| one.outcome)
}

#[test]
fn a_review_tells_what_would_run_and_writes_nothing_on_the_server() {
    let world = World::new("sample");
    let before = world.server();
    let review = world.review();
    assert_eq!(world.server(), before);
    assert!(!world.calls().contains(" pull") && !world.calls().contains(" up"));

    assert_eq!(review.active.as_ref().unwrap().to_string(), "1.1.0");
    assert_eq!(review.platform.as_deref(), Some("linux/arm64"));
    let image = review.images.first().unwrap();
    assert_eq!(image.reference, "example/shop:1.2.0");
    assert_eq!(image.digest.as_deref(), Some(NEW));
    assert_eq!(image.running.as_deref(), Some(OLD));
    assert_eq!((image.platform_ok, &image.reason), (Some(true), &None));
    assert_eq!(review.steps.unwrap().before_migrate, 2);
    assert!(review.backup);
    assert_eq!(review.bound, Bound::Enforced);
    assert_eq!(review.failure(), None);
    // The time is no part of the id; the same look gives the same id.
    assert_eq!(world.review().id, review.id);
    assert_eq!(review.id.len(), 64);
    // Shown with `--nocapture`, as a sample for the documents.
    println!(
        "{}\n{}",
        review.text(),
        serde_json::to_string_pretty(&review).unwrap()
    );
}

#[test]
fn the_steps_come_from_the_release_and_not_from_the_working_copy() {
    let world = World::new("tag");
    let edited = world
        .settings()
        .replace("migrate: [migrate]", "migrate: [a, b, c]");
    world.put("repo/orcargo.yaml", &edited);
    world.put("repo/compose.yaml", "services: {other: {image: other}}");
    let review = world.review();
    assert_eq!(review.steps.unwrap().migrate, 1);
    assert_eq!(review.images.first().unwrap().service, "app");

    world.git("git rm -q --cached orcargo.yaml");
    world.git("git -c user.name=t -c user.email=t@example.com commit -qm t && git tag -f v1.2.0");
    let review = world.review();
    assert_eq!((review.steps, review.backup), (None, false));
    assert_eq!(outcome(&review, "settings file"), Some(Outcome::Unknown));
}

#[test]
fn what_was_agreed_to_is_deployed_and_compared() {
    let world = World::new("agreed");
    let review = world.review();
    let mut person = Someone::default();
    world.deploy(Some(&review.id), true, &mut person).unwrap();
    assert!(
        person
            .saw
            .contains(&format!(" --expect app={NEW} named 32"))
            && person
                .saw
                .contains("ran update 1.2.0 --env production --yes --release "),
        "{}",
        person.saw
    );
    assert_eq!(person.artifact, Some(Artifact::Matches));
    let release = person.release.unwrap();
    assert_eq!((release.review, release.deployment.len()), (review.id, 32));
    assert_eq!(
        person.stages,
        [
            Stage::Review,
            Stage::Approval,
            Stage::Send,
            Stage::Start,
            Stage::Server,
            Stage::Verify
        ]
    );
}

#[test]
fn a_moved_tag_or_another_image_ends_an_agreement() {
    let world = World::new("moved");
    let stack = world.stack();
    let review = world.review();
    Server::new(&stack, &world, None)
        .unwrap()
        .keep(&review)
        .unwrap();
    let before = world.server();

    world.put("docker/digest", MOVED);
    let mut person = Someone::default();
    let error = world
        .deploy(Some(&review.id), true, &mut person)
        .unwrap_err();
    assert!(matches!(error, DeployError::Changed(_)), "{error}");
    assert!(error.to_string().contains(MOVED), "{error}");
    world.put("docker/digest", NEW);

    world.put("repo/more", "another commit");
    world.release("v1.2.0");
    let error = world
        .deploy(Some(&review.id), true, &mut person)
        .unwrap_err();
    assert!(
        error.to_string().contains("v1.2.0 is now commit"),
        "{error}"
    );
    assert_eq!(person.asked, 0);
    assert_eq!(world.server(), before);
}

#[test]
fn an_image_that_changes_while_the_question_waits_stops_it() {
    let world = World::new("waiting");
    let before = world.server();
    let mut person = Someone {
        meanwhile: Some(Box::new(|| world.put("docker/digest", MOVED))),
        ..Someone::default()
    };
    let error = world.deploy(None, false, &mut person).unwrap_err();
    assert!(matches!(error, DeployError::Changed(_)), "{error}");
    assert_eq!((person.asked, person.stages.len()), (1, 2));
    assert_eq!(world.server(), before);
}

#[test]
fn an_image_that_moved_on_the_way_is_told_afterwards() {
    let world = World::new("afterwards");
    world.put("docker/after", MOVED);
    world.put("docker/no-expect", "");
    let review = world.review();
    assert_eq!(review.bound, Bound::DetectedAfter);
    let mut person = Someone::default();
    world.deploy(None, true, &mut person).unwrap();
    assert_eq!(person.artifact, Some(Artifact::Differs));
    assert!(person.saw.contains("WARNING"), "{}", person.saw);
}

#[test]
fn what_cannot_be_known_is_unknown_and_stops_nothing() {
    let world = World::new("unknown");
    std::fs::remove_file(world.root.join("docker/buildx")).unwrap();
    world.put("docker/old", "");
    let review = world.review();
    let image = review.images.first().unwrap();
    assert_eq!((&image.digest, image.platform_ok), (&None, Some(true)));
    assert!(image.reason.is_some());
    assert_eq!(review.bound, Bound::NotBound);
    assert!(review.changes.is_none() && review.changes_reason.is_some());
    assert_eq!(outcome(&review, "image app"), Some(Outcome::Unknown));
    assert_eq!(outcome(&review, "changes"), Some(Outcome::Unknown));
    let mut person = Someone::default();
    world.deploy(None, true, &mut person).unwrap();
    assert_eq!(person.artifact, Some(Artifact::Unknown));

    // The last thing that is asked can fail as well.
    world.put("docker/refused", "dial tcp: connection refused");
    let review = world.review();
    assert_eq!(outcome(&review, "image app"), Some(Outcome::Unknown));
    std::fs::remove_file(world.root.join("docker/refused")).unwrap();

    // An override on the server can change anything, and git does not know it.
    world.put("docker/buildx", "");
    world.put("server/compose.override.yaml", "services: {}");
    let review = world.review();
    assert_eq!(review.images.first().unwrap().digest, None);
    assert!(review.changes.is_none());
}

#[test]
fn a_release_that_cannot_work_is_refused_unless_a_person_goes_on() {
    let world = World::new("wrong");
    let cases = [
        ("docker/processor", "amd64", "not for linux/arm64"),
        (
            "docker/refused",
            "ERROR: example/shop:1.2.0: not found",
            "does not have this image",
        ),
        (
            "docker/needs",
            "error: required variable SHOP_VERSION is missing a value: secret-value",
            "cannot do without SHOP_VERSION",
        ),
    ];
    for (file, text, why) in cases {
        let kept = std::fs::read_to_string(world.root.join(file)).ok();
        world.put(file, text);
        let review = world.review();
        let wrong = review.failure().unwrap();
        assert!(wrong.contains(why), "{wrong}");
        assert!(!wrong.contains("secret-value"), "{wrong}");
        for (approved, unattended) in [(None, true), (Some(review.id.as_str()), false)] {
            let error = world
                .deploy(approved, unattended, &mut Someone::default())
                .unwrap_err();
            assert!(matches!(error, DeployError::NotReady(_)), "{error}");
        }
        match kept {
            Some(kept) => world.put(file, &kept),
            None => std::fs::remove_file(world.root.join(file)).unwrap(),
        }
    }
    world.put("docker/processor", "amd64");
    let mut person = Someone::default();
    world.deploy(None, false, &mut person).unwrap();
    assert_eq!(person.asked, 1);
}

#[test]
fn a_release_that_nothing_can_prove_is_not_sent_unless_its_settings_say_so() {
    let world = World::new("unproven");
    let before = world.server();
    let compose = |app: &str| {
        let image = "image: 'example/shop:${SHOP_VERSION}'";
        world.put("repo/compose.yaml", &format!("services: {{app: {{{image}{app}}}, db: {{image: db, healthcheck: {{test: ok}}}}}}\n"));
        world.release("v1.2.0");
    };
    // The check of another service says nothing about the version, and neither does one that is off.
    for app in ["", ", healthcheck: {test: ok, disable: true}"] {
        compose(app);
        assert_eq!(
            outcome(&world.review(), "health proof"),
            Some(Outcome::Fail)
        );
        // Also a person at a terminal cannot go on past it.
        let mut person = Someone::default();
        let error = world.deploy(None, false, &mut person).unwrap_err();
        assert!(
            matches!(&error, DeployError::NotReady(why) if why.contains("health.required: false")),
            "{error}"
        );
        assert_eq!(person.asked, 0);
        assert_eq!(world.server(), before);
    }
    for (health, expected) in [
        ("url: 'https://shop.example.com/up'", Outcome::Ok),
        ("command: ./works.sh", Outcome::Ok),
        ("required: false", Outcome::Warn),
    ] {
        world.put(
            "repo/orcargo.yaml",
            &format!("{}    health: {{{health}}}\n", world.settings()),
        );
        world.release("v1.2.0");
        assert_eq!(
            outcome(&world.review(), "health proof"),
            Some(expected),
            "{health}"
        );
    }
    world.deploy(None, true, &mut Someone::default()).unwrap();
}

#[test]
fn a_check_that_may_stand_in_another_file_is_left_to_the_server() {
    let world = World::new("elsewhere");
    world.put(
        "repo/compose.yaml",
        "include: [more.yaml]\nservices: {app: {image: 'example/shop:${SHOP_VERSION}'}}\n",
    );
    world.release("v1.2.0");
    assert_eq!(
        outcome(&world.review(), "health proof"),
        Some(Outcome::Unknown)
    );
}

#[test]
fn no_value_of_a_setting_is_shown() {
    let world = World::new("values");
    world.put(
        "repo/compose.yaml",
        "services: {app: {image: '${SHOP_REGISTRY}/shop:${SHOP_VERSION}', environment: {KEY: '${KEY}'}}}\n",
    );
    world.release("v1.2.0");
    let review = world.review();
    let image = review.images.first().unwrap();
    assert_eq!(image.reference, "${SHOP_REGISTRY}/shop:1.2.0");
    assert_eq!(image.digest.as_deref(), Some(NEW));
    world.put(
        "docker/refused",
        "dial tcp: lookup secret-value.example: no such host",
    );
    for review in [review, world.review()] {
        let all = review.text() + &serde_json::to_string(&review).unwrap();
        assert!(!all.contains("secret-value"), "{all}");
    }
    // An image with its version is more than a version, so it stays a name as well.
    world.put(
        "server/.env",
        "SHOP_VERSION=secret-value.example/shop:1.1.0\n",
    );
    std::fs::remove_file(world.root.join("docker/refused")).unwrap();
    let review = world.review();
    assert_eq!(review.active.as_ref().unwrap().to_string(), "1.1.0");
    let all = review.text() + &serde_json::to_string(&review).unwrap();
    assert!(!all.contains("secret-value"), "{all}");
    assert_eq!(
        std::fs::read_to_string(world.root.join("docker/version")).unwrap(),
        "secret-value.example/shop:1.2.0"
    );
}

#[test]
fn a_change_that_runs_on_the_server_is_not_disturbed() {
    let world = World::new("lock");
    world.put("server/.orcargo/production/lock", "");
    program(&world.root.join("bin/flock"), "exit 1");
    let review = world.review();
    assert_eq!(outcome(&review, "other changes"), Some(Outcome::Fail));
    let mut person = Someone::default();
    let error = world.deploy(None, false, &mut person).unwrap_err();
    assert!(matches!(error, DeployError::Busy(_)), "{error}");
    assert_eq!(person.asked, 0);

    program(&world.root.join("bin/flock"), "exit 0");
    assert_eq!(outcome(&world.review(), "other changes"), Some(Outcome::Ok));
}

#[test]
fn an_orcargo_that_cannot_change_all_files_at_once_gets_none() {
    let world = World::new("too-old");
    let before = world.server();
    world.put("docker/no-release", "");
    let review = world.review();
    assert_eq!(outcome(&review, "whole release"), Some(Outcome::Warn));
    let mut person = Someone::default();
    let error = world.deploy(None, true, &mut person).unwrap_err();
    assert!(matches!(error, DeployError::TooOld), "{error}");
    assert_eq!((person.asked, world.server()), (0, before));

    // One that is sent along is asked itself, and a program that does not run there changes nothing.
    let sent = world.root.join("sent-program");
    program(&sent, "exit 1");
    let stack = world.stack();
    let deployed = Server::new(&stack, &world, None).unwrap().deploy(
        &Plan {
            version: &"1.2.0".parse().unwrap(),
            first: false,
            program: Some(&sent),
            approved: None,
            unattended: true,
            despite: None,
        },
        &mut person,
    );
    let error = deployed.unwrap_err();
    assert!(matches!(error, DeployError::AfterSending { .. }), "{error}");
    assert_eq!(
        std::fs::read_to_string(world.root.join("server/compose.yaml")).unwrap(),
        "services: {}"
    );
}
