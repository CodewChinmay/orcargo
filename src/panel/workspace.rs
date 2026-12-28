//! The workspace's declared environments and the remote deployment workflow.

use std::path::Path;
use std::time::Duration;

use serde::Deserialize;

use super::{
    failed, object, refuse, text_of, unknown, unreadable, Answer, Ask, Panel, Ready, Reply, SHOWN,
};
use crate::asker::Role;
use crate::config::{self, Stack};
use crate::deploy::Server;
use crate::job::{ChangeOrder, Jobs, Order};
use crate::machine::{Local, Machine};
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
            return self.environments(file, ask.caller.role);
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
                if !is_deployment(&job.title) {
                    return Err(unknown());
                }
                ready.job(&format!("id={id}&after={after}"))
            }
            "workspace/reply" => {
                let AnswerJob { environment, reply } = object(ask.body).ok_or_else(invalid)?;
                let ready = remote(file, &environment)?;
                let job = ready.jobs().read(reply.job).map_err(unreadable)?;
                if !is_deployment(&job.title) {
                    return Err(unknown());
                }
                ready.answer_job(&ask.caller.asker, &reply)
            }
            _ => Err(unknown()),
        }
    }

    fn environments(&self, file: &Path, role: Role) -> Answer {
        let text = std::fs::read_to_string(file).map_err(unreadable)?;
        let config = config::parse(&text, file).map_err(|error| failed(error.to_string()))?;
        let sites = self.sites();
        let environments: Vec<_> = config.environments().map(|(name, settings)| {
            let listed = sites.iter().find(|site| site.ready.as_ref().is_ok_and(|ready| {
                ready.stack.file == file && ready.stack.environment == name
            }));
            let server = settings.server.as_ref().map(|server| json!({
                "address": if role == Role::Owner { server.address.as_deref() } else { None },
                "folder": if role == Role::Owner { Some(server.folder.as_str()) } else { None },
                "can_install": role == Role::Owner && !settings.install.is_empty(),
                "can_update": role == Role::Owner && settings.update.is_some(),
            }));
            let deployment = if server.is_some() && role == Role::Owner {
                config::load(file, Some(name)).ok().and_then(|stack| {
                    Jobs::of(&stack).recent(SHOWN).ok().and_then(|jobs| jobs.into_iter().filter(|job| is_deployment(&job.title)).max_by_key(|job| job.id))
                }).map(|job| json!({"id": job.id, "title":job.title, "running": job.running, "finished":job.finished, "failed": job.problem.is_some()}))
            } else { None };
            json!({"name": name, "stack": listed.map(|site| site.number), "server": server, "deployment": deployment})
        }).collect();
        text_of(&json!({ "name": config.name, "environments": environments }))
    }
}

fn is_deployment(title: &str) -> bool {
    title.starts_with("Deploy ")
}

fn remote(file: &Path, environment: &str) -> Result<Ready<Local>, super::Refusal> {
    let stack = config::load(file, Some(environment)).map_err(|error| failed(error.to_string()))?;
    if stack.settings.server.is_none() {
        return Err(unknown());
    }
    let machine = Local::new(stack.folder.clone());
    Ok(Ready { stack, machine })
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
