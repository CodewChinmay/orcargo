//! The workspace's declared environments and the remote deployment workflow.

use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::{
    failed, object, refuse, text_of, unknown, unreadable, Answer, Ask, Panel, Ready, Reply,
};
use crate::asker::{Caller, Role};
use crate::config::{self, Stack};
use crate::deploy::Server;
use crate::job::{ChangeOrder, Followed, Job, Jobs, Order};
use crate::machine::{Local, Machine};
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
                } = object(ask.body).ok_or_else(invalid)?;
                let ready = remote(file, &environment)?;
                let target = ready.stack.settings.server.as_ref().ok_or_else(unknown)?;
                if target.address.as_deref() != Some(address.as_str()) || target.folder != folder {
                    return Err(refuse(
                        StatusCode::CONFLICT,
                        "the server target changed. Reopen the deployment form to review it",
                    ));
                }
                if (first && ready.stack.settings.install.is_empty())
                    || (!first && ready.stack.settings.update.is_none())
                {
                    return Err(refuse(
                        StatusCode::CONFLICT,
                        "this deployment method is not configured for the environment",
                    ));
                }
                Server::for_panel(&ready.stack, &ready.machine)
                    .map_err(|error| failed(error.to_string()))?;
                ready.begin_order(
                    &self.launch,
                    &ask.caller.asker,
                    &Order::Change(ChangeOrder::Deploy {
                        version,
                        first,
                        address,
                        folder,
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
