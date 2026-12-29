//! What uses the disk of the machine, as the page asks for it, against a pretend Docker.

#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    reason = "a panic here is the failure report"
)]

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::http::StatusCode;
use orcargo::asker::{Asker, Caller, Role};
use orcargo::config::{self, Stack};
use orcargo::machine::{Machine, Output, RunError};
use orcargo::panel::{Ask, Panel, Refusal};
use serde_json::{json, Value};

const TOTALS: &str = r#"{"Active":"1","Reclaimable":"2.194GB (13%)","Size":"16.79GB","TotalCount":"6","Type":"Images"}
{"Active":"1","Reclaimable":"659MB (37%)","Size":"1.759GB","TotalCount":"3","Type":"Containers"}
{"Active":"2","Reclaimable":"15.98GB (17%)","Size":"90.32GB","TotalCount":"4","Type":"Local Volumes"}
{"Active":"0","Reclaimable":"0B","Size":"0B","TotalCount":"9","Type":"Build Cache"}
"#;

fn image(id: &str, repository: &str, tag: &str, sizes: [&str; 2], containers: &str) -> String {
    let [size, unique] = sizes;
    format!(
        r#"{{"ID":"sha256:{id}","Repository":"{repository}","Tag":"{tag}","Size":"{size}","SharedSize":"1MB","UniqueSize":"{unique}","Containers":"{containers}"}}"#
    )
}

/// Six images: one that runs, the one the last update came from, an older one, one of a stack that
/// is not in the list, one that the stack names by a second name only, and one without a name.
fn images() -> String {
    [
        image("aa", "shop", "1.1", ["700MB", "20MB"], "1"),
        image("bb", "shop", "1.0", ["690MB", "12.29MB"], "0"),
        image("cc", "shop", "0.9", ["680MB", "N/A"], "0"),
        image("dd", "elsewhere/blog", "3", ["1.2GB", "1.1GB"], "0"),
        image("ee", "mirror/mail", "7", ["50MB", "50MB"], "0"),
        image("ff", "<none>", "<none>", ["N/A", "N/A"], "0"),
    ]
    .join("\n")
}

const NAMES: &str = "sha256:aa\tshop\t1.1\nsha256:bb\tshop\t1.0\nsha256:cc\tshop\t0.9\n\
    sha256:dd\telsewhere/blog\t3\nsha256:ee\tmirror/mail\t7\nsha256:ee\tmail\t7\n\
    sha256:ff\t<none>\t<none>\n";

const HISTORY: &str = r#"{"event":"started","time":100,"kind":"update","from":"1.0","to":"1.1","first":100,"before":null}
{"event":"finished","time":120,"ending":"succeeded","message":""}
"#;

#[derive(Default)]
struct Docker {
    /// Every program that was started.
    ran: Mutex<Vec<String>>,
    now: AtomicU64,
    /// Docker gives no answer in time.
    slow: AtomicBool,
    /// Docker runs in a virtual machine: its folder is not here.
    elsewhere: AtomicBool,
    /// The Compose file of the stack cannot be read.
    broken_stack: AtomicBool,
}

impl Docker {
    fn ran(&self, start: &str) -> usize {
        let ran = self.ran.lock().unwrap();
        ran.iter().filter(|line| line.starts_with(start)).count()
    }
}

fn good(stdout: &str) -> Output {
    Output {
        success: true,
        stdout: stdout.to_owned(),
        stderr: String::new(),
    }
}

#[derive(Clone)]
struct Shared(Arc<Docker>);

impl Machine for Shared {
    fn run(&self, program: &str, args: &[&str], limit: Duration) -> Result<Output, RunError> {
        let line = format!("{program} {}", args.join(" "));
        self.0.ran.lock().unwrap().push(line.clone());
        if line.starts_with("docker system df") {
            // Measuring takes a while.
            self.0.now.fetch_add(4, Ordering::SeqCst);
            if self.0.slow.load(Ordering::SeqCst) {
                return Err(RunError::TooSlow {
                    program: program.to_owned(),
                    limit,
                });
            }
        }
        Ok(match line.as_str() {
            "docker system df --format {{json .}}" => good(TOTALS),
            "docker system df -v --format {{range .Images}}{{json .}}{{println}}{{end}}" => {
                good(&images())
            }
            r"docker image ls --no-trunc --format {{.ID}}\t{{.Repository}}\t{{.Tag}}" => {
                good(NAMES)
            }
            "docker info --format {{json .}}" => {
                good(r#"{"ServerVersion":"27","MemTotal":1,"DockerRootDir":"/var/lib/docker"}"#)
            }
            "df -Pk /var/lib/docker" => good(
                "Filesystem 1024-blocks Used Available Capacity Mounted\n/dev/a 1000000 860000 140000 86% /\n",
            ),
            _ if line.contains("config --format json") => {
                if self.0.broken_stack.load(Ordering::SeqCst) || line.contains("-unreadable") {
                    return Ok(Output {
                        stderr: "the value topsecret1 is not a port".to_owned(),
                        ..Output::default()
                    });
                }
                good(
                    r#"{"name":"shop","services":{"app":{"image":"docker.io/library/shop:1.1"},"mail":{"image":"mail:7"},"built":{}}}"#,
                )
            }
            _ => panic!("the look runs nothing else: {line}"),
        })
    }
    fn feed(&self, _: &str, _: &[&str], _: &str, _: Duration) -> Result<Output, RunError> {
        unreachable!("a look sends nothing")
    }
    fn step(&self, _: &str, _: &[(&str, &str)], _: &mut dyn FnMut(&str)) -> Result<bool, RunError> {
        unreachable!("a look runs no step of the settings file")
    }
    fn read(&self, path: &Path) -> std::io::Result<String> {
        if path.ends_with("history.jsonl") {
            Ok(HISTORY.to_owned())
        } else {
            Err(std::io::ErrorKind::NotFound.into())
        }
    }
    fn replace(&self, _: &Path, _: &str) -> std::io::Result<()> {
        unreachable!("a look writes nothing")
    }
    fn create(&self, _: &Path, _: &str) -> std::io::Result<()> {
        unreachable!("a look writes nothing")
    }
    fn list(&self, _: &Path) -> std::io::Result<Vec<String>> {
        unreachable!("a look lists no folder")
    }
    fn append(&self, _: &Path, _: &str) -> std::io::Result<()> {
        unreachable!("a look writes nothing")
    }
    fn has_variable(&self, _: &str) -> bool {
        false
    }
    fn locked(&self, _: &Path) -> bool {
        false
    }
    fn wait(&self, _: Duration) {}
    fn exists(&self, path: &Path) -> bool {
        path == Path::new("/var/lib/docker") && !self.0.elsewhere.load(Ordering::SeqCst)
    }
    fn port_in_use(&self, _: &str, _: u16) -> bool {
        false
    }
    fn now(&self) -> u64 {
        self.0.now.load(Ordering::SeqCst)
    }
}

fn stack(name: &str) -> Stack {
    let folder: PathBuf =
        std::env::temp_dir().join(format!("orcargo-disk-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join(config::FILE_NAME);
    std::fs::write(
        &path,
        "version: 1\nname: shop\nenvironments:\n  production:\n    compose_file: compose.yaml\n",
    )
    .unwrap();
    config::load(&path, None).unwrap()
}

struct Page {
    panel: Panel<Shared>,
    docker: Arc<Docker>,
    folders: Vec<PathBuf>,
}

impl Page {
    fn new(name: &str) -> Self {
        Self::of(&[name])
    }

    /// A page for these stacks. One whose name ends in `-unreadable` has a broken Compose file.
    fn of(names: &[&str]) -> Self {
        let docker = Arc::new(Docker::default());
        docker.now.store(1_800_000_000, Ordering::SeqCst);
        let stacks: Vec<_> = names
            .iter()
            .map(|name| (stack(name), Shared(docker.clone())))
            .collect();
        let folders = stacks
            .iter()
            .map(|(stack, _)| stack.folder.clone())
            .collect();
        let panel = Panel::new(
            stacks,
            Box::new(|_, _, _, _| unreachable!("a look orders no change")),
        );
        Self {
            panel,
            docker,
            folders,
        }
    }

    fn ask_as(&self, role: Role, method: &str, path: &str) -> Result<Value, Refusal> {
        self.panel
            .answer(Ask {
                caller: &Caller::new(Asker::WebKey, role),
                method,
                path,
                query: "",
                body: "",
            })
            .map(|text| serde_json::from_str(&text).unwrap())
    }

    fn read(&self) -> Value {
        self.ask_as(Role::Operator, "GET", "disk").unwrap()
    }

    fn look(&self) -> Value {
        self.ask_as(Role::Operator, "POST", "disk/look").unwrap()
    }

    fn later(&self, seconds: u64) {
        self.docker.now.fetch_add(seconds, Ordering::SeqCst);
    }
}

impl Drop for Page {
    fn drop(&mut self) {
        for folder in &self.folders {
            drop(std::fs::remove_dir_all(folder));
        }
    }
}

#[test]
fn reading_asks_docker_nothing_and_only_a_look_does() {
    let page = Page::new("reading");
    for _ in 0..20 {
        assert_eq!(
            page.read(),
            json!({ "looking": null, "rest": 0, "age": null, "answer": null })
        );
    }
    assert_eq!(page.docker.ran(""), 0);

    let first = page.look();
    assert_eq!(first["answer"]["looked"], 1_800_000_000_u64);
    // The two questions about sizes are asked at the same time, and each took four seconds here.
    assert_eq!(first["answer"]["took"], 8);
    assert_eq!(page.docker.ran("docker system df"), 2);

    // A page that stays open reads again and again, and people press the button again.
    page.later(10);
    for _ in 0..20 {
        assert_eq!(page.read()["age"], 18);
        assert_eq!(page.look()["answer"], first["answer"]);
    }
    assert_eq!(page.docker.ran("docker system df"), 2);
    assert_eq!(page.read()["rest"], 42);

    // After the rest a look is a new one.
    page.later(42);
    let second = page.look();
    assert_eq!(second["answer"]["looked"], 1_800_000_060_u64);
    assert_eq!(page.docker.ran("docker system df"), 4);
    // Nothing but questions was run.
    for line in page.docker.ran.lock().unwrap().iter() {
        let asks = [
            "docker system df",
            "docker image ls",
            "docker info",
            "df -Pk",
        ];
        assert!(
            asks.iter().any(|ask| line.starts_with(ask)) || line.contains(" config --format json"),
            "{line}"
        );
    }
}

#[test]
fn shows_the_totals_the_disk_and_each_unused_image_with_who_may_need_it() {
    let page = Page::new("marks");
    let answer = page.look()["answer"].clone();
    assert_eq!(
        answer["disk"],
        json!({ "folder": "/var/lib/docker", "total": 1_024_000_000, "free": 143_360_000, "used_percent": 86 })
    );
    assert_eq!(
        answer["docker"]["images"],
        json!({ "count": 6, "active": 1, "size": 16_790_000_000_u64, "reclaimable": 2_194_000_000_u64 })
    );
    assert_eq!(answer["docker"]["volumes"]["size"], 90_320_000_000_u64);
    assert_eq!(answer["docker"]["build_cache"]["size"], 0);

    let images = answer["unused_images"].as_array().unwrap();
    let of = |id: &str| {
        images
            .iter()
            .find(|image| image["id"] == format!("sha256:{id}"))
            .unwrap_or_else(|| panic!("{id} is not listed"))
    };
    let need = |id: &str| of(id)["stacks"][0]["need"].clone();
    // The largest first, and the one without a size last. The image that runs is not in it.
    let order: Vec<&str> = images
        .iter()
        .map(|one| one["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        order,
        [
            "sha256:dd",
            "sha256:bb",
            "sha256:cc",
            "sha256:ee",
            "sha256:ff"
        ]
    );

    // The last update came from 1.0, so going back starts it.
    assert_eq!(need("bb"), "previous");
    assert_eq!(of("bb")["stacks"][0]["name"], "shop");
    assert_eq!(of("bb")["unique"], 12_290_000);
    // An older version of the stack's image: of the stack, and not needed to go back.
    assert_eq!(need("cc"), Value::Null);
    assert_eq!(of("cc")["stacks"].as_array().unwrap().len(), 1);
    // What Docker did not measure is not known, which is not zero.
    assert_eq!(of("cc")["unique"], Value::Null);
    assert_eq!(of("ff")["size"], Value::Null);
    // Named by the stack through its second name only.
    assert_eq!(of("ee")["names"], json!(["mirror/mail:7", "mail:7"]));
    assert_eq!(need("ee"), "current");
    // An image of a stack that is not in the list, and one without a name: Orcargo knows nothing.
    assert_eq!(of("dd")["stacks"], json!([]));
    assert_eq!(of("ff")["stacks"], json!([]));
    assert_eq!(of("ff")["names"], json!([]));
    assert_eq!(answer["stacks_not_read"], json!([]));
    // No field adds the sizes of images up, and none calls anything safe.
    assert!(!answer.to_string().contains("safe"));
}

#[test]
fn what_docker_did_not_say_is_unknown_and_never_zero() {
    let page = Page::new("slow");
    page.docker.slow.store(true, Ordering::SeqCst);
    page.docker.elsewhere.store(true, Ordering::SeqCst);
    let answer = page.look()["answer"].clone();
    for part in ["disk", "docker", "unused_images"] {
        assert_eq!(answer[part], Value::Null, "{part}");
    }
    let why = |part: &str| answer[part].as_str().unwrap().to_owned();
    assert!(why("docker_problem").contains("no answer within 120 seconds"));
    assert!(why("images_problem").contains("no answer within 120 seconds"));
    assert!(why("disk_problem").contains("not visible from here"));
    // A look that failed rests like any other: a machine in trouble is not asked again and again.
    page.look();
    assert_eq!(page.docker.ran("docker system df"), 2);
}

#[test]
fn a_stack_that_cannot_say_what_it_needs_is_named_and_its_message_is_not_shown() {
    let page = Page::new("unread");
    page.docker.broken_stack.store(true, Ordering::SeqCst);
    let answer = page.look()["answer"].clone();
    assert_eq!(
        answer["stacks_not_read"],
        json!([{ "number": 0, "name": "shop", "environment": "production" }])
    );
    let images = answer["unused_images"].as_array().unwrap();
    assert_eq!(images.len(), 5);
    assert!(images.iter().all(|image| image["stacks"] == json!([])));
    assert!(!answer.to_string().contains("topsecret1"));
}

#[test]
fn a_viewer_reads_the_numbers_and_no_name_of_an_image() {
    let page = Page::new("viewer");
    page.look();
    let hidden = "The details are for operators.";
    let answer = page.ask_as(Role::Viewer, "GET", "disk").unwrap()["answer"].clone();
    let text = answer.to_string();
    for name in ["shop:", "elsewhere", "mail", "sha256"] {
        assert!(!text.contains(name), "{name} in {text}");
    }
    let images = answer["unused_images"].as_array().unwrap();
    assert_eq!(images[0]["id"], hidden);
    assert_eq!(images[0]["names"], json!([hidden]));
    assert_eq!(images[0]["size"], 1_200_000_000);
    // Which of the listed stacks needs an image is no secret: a viewer sees those stacks.
    assert_eq!(images[1]["stacks"][0]["need"], "previous");
    assert_eq!(answer["docker"]["images"]["count"], 6);
    assert_eq!(answer["disk"]["used_percent"], 86);
}

#[test]
fn only_the_two_addresses_exist() {
    let page = Page::new("addresses");
    for (method, path) in [
        ("POST", "disk"),
        ("GET", "disk/look"),
        ("GET", "disk/prune"),
        ("POST", "disk/prune"),
        ("DELETE", "disk"),
        ("POST", "disk/look/again"),
    ] {
        let refusal = page.ask_as(Role::Owner, method, path).unwrap_err();
        assert_eq!(refusal.status, StatusCode::NOT_FOUND, "{method} {path}");
    }
    assert_eq!(page.docker.ran(""), 0);
}

/// Every path of fields in a value, such as `answer.docker.images.size`.
fn fields(value: &Value, at: &str, all: &mut BTreeSet<String>) {
    match value {
        Value::Object(map) => {
            for (key, value) in map {
                let path = format!("{at}.{key}");
                fields(value, &path, all);
                all.insert(path);
            }
        }
        Value::Array(list) => list.iter().for_each(|value| fields(value, at, all)),
        _ => {}
    }
}

#[test]
fn the_api_page_shows_the_fields_of_a_full_answer() {
    let doc = include_str!("../docs/api.md");
    let (_, section) = doc.split_once("### `GET disk`\n").unwrap();
    let shown: Value = section
        .split("```json answer\n")
        .nth(2)
        .and_then(|block| block.split_once("```"))
        .map(|(text, _)| serde_json::from_str(text).unwrap())
        .unwrap();
    let page = Page::of(&["shape", "shape-unreadable"]);
    let (mut written, mut real) = (BTreeSet::new(), BTreeSet::new());
    fields(&shown, "", &mut written);
    fields(&page.look(), "", &mut real);
    assert_eq!(written, real);
}
