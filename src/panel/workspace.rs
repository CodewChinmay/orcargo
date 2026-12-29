//! The workspace's declared environments and the remote deployment workflow.

use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::{
    failed, object, refuse, text_of, unknown, unreadable, Answer, Ask, Panel, Ready, Reply,
};
use crate::asker::{Caller, Role};
use crate::config::{self, Stack};
use crate::deploy::{DeployError, Server};
use crate::job::{ChangeOrder, Followed, Job, Jobs, Order};
use crate::machine::{Local, Machine};
use crate::rules::{self, Reason};
use crate::timeline::Timeline;
use crate::trust;
use crate::version::Version;
use axum::http::StatusCode;
use serde_json::{json, Value};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Environment {
    environment: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Start {
    environment: String,
    version: Version,
    first: bool,
    address: String,
    folder: String,
    review: String,
    /// Why it goes on even when the rules of the environment refuse it.
    #[serde(default, rename = "override")]
    despite: Option<Reason>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Review {
    environment: String,
    version: Version,
    first: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Log {
    environment: String,
    id: u64,
    after: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AnswerJob {
    environment: String,
    reply: Reply,
}

impl<M: Machine + Sync> Panel<M> {
    pub(super) fn workspace_answer(&self, ask: Ask<'_>) -> Answer {
        let Some(file) = &self.workspace else {
            return if ask.path == "workspace" {
                text_of(&Value::Null)
            } else {
                Err(unknown())
            };
        };
        trust::settings_file(file).map_err(|error| failed(error.to_string()))?;
        if ask.path == "workspace" && ask.method == "GET" {
            return self.environments(file, ask.caller);
        }
        // These routes are only for a person who owns this workspace panel.
        if ask.method != "POST" || ask.caller.role != Role::Owner || ask.caller.asker.is_key() {
            return Err(unknown());
        }
        let invalid = || {
            refuse(
                StatusCode::BAD_REQUEST,
                "choose an environment of this workspace",
            )
        };
        match ask.path {
            "workspace/status" | "workspace/check" | "workspace/versions" => {
                let request: Environment = object(ask.body).ok_or_else(invalid)?;
                let ready = remote(file, &request.environment)?;
                if ask.path == "workspace/versions" {
                    text_of(&versions(&ready)?)
                } else {
                    let server = Server::for_panel(&ready.stack, &ready.machine)
                        .map_err(|error| failed(error.to_string()))?;
                    let report = server
                        .report(ask.path == "workspace/check")
                        .map_err(|error| failed(error.to_string()))?;
                    text_of(&report)
                }
            }
            "workspace/review" => review(file, &object(ask.body).ok_or_else(invalid)?),
            "workspace/timeline" => {
                let request: Environment = object(ask.body).ok_or_else(invalid)?;
                timeline(&remote(file, &request.environment)?)
            }
            "workspace/deploy" => {
                let Start {
                    environment,
                    version,
                    first,
                    address,
                    folder,
                    review,
                    despite,
                } = object(ask.body).ok_or_else(invalid)?;
                let ready = remote(file, &environment)?;
                let target = ready.stack.settings.server.as_ref().ok_or_else(unknown)?;
                if target.address.as_deref() != Some(address.as_str()) || target.folder != folder {
                    return Err(refuse(
                        StatusCode::CONFLICT,
                        "the server target changed. Reopen the deployment form to review it",
                    ));
                }
                configured(&ready.stack, first)?;
                let server = Server::for_panel(&ready.stack, &ready.machine)
                    .map_err(|error| failed(error.to_string()))?;
                approved(&server, &review, despite.is_some())?;
                ready.begin_order(
                    &self.launch,
                    &ask.caller.asker,
                    &Order::Change(ChangeOrder::Deploy {
                        version,
                        first,
                        address,
                        folder,
                        review,
                        despite,
                    }),
                )
            }
            "workspace/job" => {
                let Log {
                    environment,
                    id,
                    after,
                } = object(ask.body).ok_or_else(invalid)?;
                let ready = remote(file, &environment)?;
                let job = ready.jobs().read(id).map_err(unreadable)?;
                if !job.is_deployment() {
                    return Err(unknown());
                }
                ready.job(&format!("id={id}&after={after}"), Job::is_deployment)
            }
            "workspace/reply" => {
                let AnswerJob { environment, reply } = object(ask.body).ok_or_else(invalid)?;
                let ready = remote(file, &environment)?;
                let job = ready.jobs().read(reply.job).map_err(unreadable)?;
                if !job.is_deployment() {
                    return Err(unknown());
                }
                ready.answer_job(&ask.caller.asker, &reply)
            }
            _ => Err(unknown()),
        }
    }

    fn environments(&self, file: &Path, caller: &Caller) -> Answer {
        // A key is never the owner here, whoever it belongs to.
        let owner = caller.role == Role::Owner && !caller.asker.is_key();
        let text = std::fs::read_to_string(file).map_err(unreadable)?;
        let config = config::parse(&text, file).map_err(|error| failed(error.to_string()))?;
        let sites = self.sites();
        let environments: Vec<_> = config.environments().map(|(name, settings)| {
            let listed = sites.iter().find(|site| site.ready.as_ref().is_ok_and(|ready| {
                ready.stack.file == file && ready.stack.environment == name
            }));
            let server = settings.server.as_ref().map(|server| json!({
                "address": if owner { server.address.as_deref() } else { None },
                "folder": if owner { Some(server.folder.as_str()) } else { None },
                "can_install": owner && !settings.install.is_empty(),
                "can_update": owner && settings.update.is_some(),
            }));
            let deployment = if server.is_some() && owner {
                config::load(file, Some(name)).ok().and_then(|stack| {
                    Jobs::of(&stack).recent(1, Job::is_deployment).ok().and_then(|jobs| jobs.into_iter().next())
                }).map(|job| Deployment { id: job.id, failed: job.problem.is_some(), title: job.title, running: job.running, finished: job.finished, followed: job.followed })
            } else { None };
            json!({"name": name, "stack": listed.map(|site| site.number), "server": server, "deployment": deployment})
        }).collect();
        text_of(&json!({ "name": config.name, "environments": environments }))
    }
}

/// Shows what a deployment would bring. Nothing is started, and nothing is written on the server.
fn review(file: &Path, request: &Review) -> Answer {
    let ready = remote(file, &request.environment)?;
    configured(&ready.stack, request.first)?;
    let server = Server::for_panel(&ready.stack, &ready.machine)
        .map_err(|error| failed(error.to_string()))?;
    let review = server
        .review(&request.version, request.first)
        .map_err(|error| match error {
            DeployError::NoTag(_) => refuse(StatusCode::CONFLICT, error.to_string()),
            error => failed(error.to_string()),
        })?;
    // Without it a later refusal cannot name what changed, and refuses all the same.
    drop(server.keep(&review));
    text_of(&review)
}

/// Refuses early what the job would refuse too: the job makes the review again and decides.
fn approved(server: &Server<'_>, id: &str, despite: bool) -> Result<(), super::Refusal> {
    if id.len() != 64 || !id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(refuse(
            StatusCode::BAD_REQUEST,
            "review the release before deploying it",
        ));
    }
    // The rules of the environment are the only finding that a reason gets past.
    let passed = if despite { rules::LABEL } else { "" };
    let kept = server.kept(id);
    match kept.and_then(|review| review.failure_beside(passed)) {
        Some(wrong) => Err(refuse(
            StatusCode::CONFLICT,
            format!("the review found what must be fixed first: {wrong}"),
        )),
        None => Ok(()),
    }
}

fn configured(stack: &Stack, first: bool) -> Result<(), super::Refusal> {
    let settings = &stack.settings;
    if (first && settings.install.is_empty()) || (!first && settings.update.is_none()) {
        return Err(refuse(
            StatusCode::CONFLICT,
            "this deployment method is not configured for the environment",
        ));
    }
    Ok(())
}

/// The last deployment of an environment, for an owner.
#[derive(Serialize)]
struct Deployment {
    id: u64,
    title: String,
    running: bool,
    finished: Option<u64>,
    failed: bool,
    #[serde(flatten)]
    followed: Followed,
}

fn remote(file: &Path, environment: &str) -> Result<Ready<Local>, super::Refusal> {
    let stack = config::load(file, Some(environment)).map_err(|error| failed(error.to_string()))?;
    if stack.settings.server.is_none() {
        return Err(unknown());
    }
    let machine = Local::new(stack.folder.clone());
    Ok(Ready { stack, machine })
}

fn timeline(ready: &Ready<Local>) -> Answer {
    let timeline =
        Timeline::read(&ready.stack, &ready.machine).map_err(|error| failed(error.to_string()))?;
    text_of(&timeline)
}

fn versions(ready: &Ready<Local>) -> Result<Vec<String>, super::Refusal> {
    let Stack { settings, .. } = &ready.stack;
    let prefix = &settings.server.as_ref().ok_or_else(unknown)?.tag_prefix;
    let listed = ready
        .machine
        .run(
            "git",
            &[
                "for-each-ref",
                "--sort=-version:refname",
                "--format=%(refname:strip=2)",
                "refs/tags",
            ],
            Duration::from_secs(5),
        )
        .map_err(|error| failed(error.to_string()))?;
    if !listed.success {
        return Err(failed("could not list the Git tags in this workspace"));
    }
    Ok(listed
        .stdout
        .lines()
        .filter_map(|tag| {
            let version = tag.strip_prefix(prefix)?;
            version.parse::<Version>().ok()?;
            Some(version.to_owned())
        })
        .take(50)
        .collect())
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::PathBuf;
    use std::process::Command;
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::asker::{Asker, Caller};

    const ID: &str = "4444444444444444444444444444444444444444444444444444444444444444";

    struct World {
        root: PathBuf,
        panel: Panel<Local>,
        orders: Arc<Mutex<Vec<String>>>,
    }

    impl Drop for World {
        fn drop(&mut self) {
            drop(std::fs::remove_dir_all(&self.root));
        }
    }

    fn person(role: Role) -> Caller {
        let asker = json!({"kind": "person", "id": 1, "name": "ann"});
        Caller::new(serde_json::from_value(asker).unwrap(), role)
    }

    impl World {
        fn new(name: &str) -> Self {
            // Beside the test program: a folder that others may write in, such as /tmp, is refused.
            let program = std::env::current_exe().unwrap().canonicalize().unwrap();
            let root =
                program.with_file_name(format!("orcargo-workspace-{name}-{}", std::process::id()));
            drop(std::fs::remove_dir_all(&root));
            std::fs::create_dir_all(&root).unwrap();
            std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
            let file = root.join("orcargo.yaml");
            std::fs::write(
                &file,
                "version: 1
name: shop
environments:
  production:
    compose_file: compose.yaml
    env_file: .env
    version_setting: SHOP_VERSION
    update: {before_migrate: [pull], after_migrate: [start]}
    server: {address: shop, folder: /srv/shop, tag_prefix: v}
",
            )
            .unwrap();
            let orders = Arc::new(Mutex::new(Vec::new()));
            let taken = Arc::clone(&orders);
            let launch: super::super::Launch = Box::new(move |_, _, order, _| {
                taken.lock().unwrap().push(order.to_owned());
                Ok(())
            });
            Self {
                root,
                panel: Panel::new(Vec::new(), launch).workspace(Some(file)),
                orders,
            }
        }

        fn ask(&self, caller: &Caller, path: &str, body: &Value) -> Result<Value, StatusCode> {
            let body = body.to_string();
            self.panel
                .answer(Ask {
                    caller,
                    method: "POST",
                    path,
                    query: "",
                    body: &body,
                })
                .map(|answer| serde_json::from_str(&answer).unwrap())
                .map_err(|refusal| refusal.status)
        }
    }

    fn start(review: &str) -> Value {
        json!({"environment": "production", "version": "1.2.0", "first": false,
               "address": "shop", "folder": "/srv/shop", "review": review})
    }

    #[test]
    fn a_deployment_needs_a_review_and_the_target_that_was_shown() {
        let world = World::new("start");
        let owner = person(Role::Owner);
        let mut without = start(ID);
        without.as_object_mut().unwrap().remove("review");
        for body in [without, start("yes"), start(&ID.replace('4', "x"))] {
            let refused = world.ask(&owner, "workspace/deploy", &body);
            assert_eq!(refused, Err(StatusCode::BAD_REQUEST));
        }
        for (field, value) in [("address", "other"), ("folder", "/srv/other")] {
            let mut body = start(ID);
            body[field] = json!(value);
            let refused = world.ask(&owner, "workspace/deploy", &body);
            assert_eq!(refused, Err(StatusCode::CONFLICT), "{field}");
        }
        assert!(world.orders.lock().unwrap().is_empty());
        world.ask(&owner, "workspace/deploy", &start(ID)).unwrap();
        let order: Value = serde_json::from_str(&world.orders.lock().unwrap()[0]).unwrap();
        assert_eq!(order["review"], ID);
    }

    #[test]
    fn a_review_is_for_an_owner_in_person() {
        let world = World::new("who");
        let body = json!({"environment": "production", "version": "1.2.0", "first": false});
        let key = json!({"kind": "key", "id": 1, "name": "ci", "person_id": 1, "person": "ann"});
        let key: Asker = serde_json::from_value(key).unwrap();
        for caller in [
            person(Role::Viewer),
            person(Role::Operator),
            person(Role::Admin),
            Caller::new(key, Role::Owner),
        ] {
            let refused = world.ask(&caller, "workspace/review", &body);
            assert_eq!(refused, Err(StatusCode::NOT_FOUND));
        }
        let first = json!({"environment": "production", "version": "1.2.0", "first": true});
        let refused = world.ask(&person(Role::Owner), "workspace/review", &first);
        assert_eq!(refused, Err(StatusCode::CONFLICT));
    }

    /// The panel starts the `ssh` of the machine, so this test runs again as a program of its own that
    /// finds a pretend one first.
    #[test]
    fn a_review_that_shows_a_failure_cannot_be_deployed() {
        const INNER: &str = "ORCARGO_TEST_REVIEW";
        let world = World::new("review");
        if std::env::var_os(INNER).is_none() {
            let bin = world.root.join("bin");
            std::fs::create_dir(&bin).unwrap();
            // Whatever it is asked, the server says that a deployment runs there.
            let answer = "#!/bin/sh\ncat >/dev/null\nprintf 'orcargo-part facts\\nform bare\\nactive 1.1.0\\nenv yes\\n\
                          deploy runs\\n\\norcargo-part running\\norcargo-code 0\\n\\n'\n";
            std::fs::write(bin.join("ssh"), answer).unwrap();
            let rights = std::fs::Permissions::from_mode(0o755);
            std::fs::set_permissions(bin.join("ssh"), rights).unwrap();
            let path = std::env::var("PATH").unwrap();
            let done = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "panel::workspace::tests::a_review_that_shows_a_failure_cannot_be_deployed",
                ])
                .env(INNER, "1")
                .env("PATH", format!("{}:{path}", bin.display()))
                .output()
                .unwrap();
            let said = String::from_utf8_lossy(&done.stdout);
            assert!(done.status.success() && said.contains("1 passed"), "{said}");
            return;
        }
        let owner = person(Role::Owner);
        let body = json!({"environment": "production", "version": "1.2.0", "first": false});
        let git = |line: &str| {
            let mut sh = Command::new("sh");
            let done = sh.args(["-c", line]).current_dir(&world.root).output();
            assert!(done.unwrap().status.success(), "{line}");
        };
        git("git init -q && git add orcargo.yaml && git -c user.name=t -c user.email=t@example.com commit -qm t");
        let refused = world.ask(&owner, "workspace/review", &body);
        assert_eq!(refused, Err(StatusCode::CONFLICT), "there is no tag yet");
        git("git tag v1.2.0");
        let review = world.ask(&owner, "workspace/review", &body).unwrap();
        assert_eq!(review["active"], "1.1.0");
        assert_eq!(review["bound"], "not_bound");
        let failed = review["findings"].as_array().unwrap().iter();
        assert!(failed.clone().any(|finding| finding["outcome"] == "fail"));
        let id = review["id"].as_str().unwrap();
        let refused = world.ask(&owner, "workspace/deploy", &start(id));
        assert_eq!(refused, Err(StatusCode::CONFLICT));
        assert!(world.orders.lock().unwrap().is_empty());
    }
}
