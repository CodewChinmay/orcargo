//! What Docker Compose tells about a stack.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::config::Stack;
use crate::machine::{Machine, Output};

const LIMIT: Duration = Duration::from_secs(30);
/// Starting can fetch or build images first.
const START_LIMIT: Duration = Duration::from_mins(10);
/// Docker gives a program ten seconds to stop by itself; a stack may ask for more.
const STOP_LIMIT: Duration = Duration::from_mins(5);

/// One container, as `docker compose ps` describes it.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Container {
    /// Full container ID as Compose reports it.
    #[serde(default)]
    #[serde(rename = "ID", alias = "Id")]
    pub(crate) id: String,
    /// Its own name.
    pub name: String,
    /// Its service in the Compose file.
    pub service: String,
    /// The image it runs.
    #[serde(default)]
    pub image: String,
    /// `running`, `exited`, `restarting` and so on.
    pub state: String,
    /// `healthy`, `unhealthy`, `starting`, or empty without a health check.
    #[serde(default)]
    pub health: String,
    /// The exit code when it stopped.
    #[serde(default)]
    pub exit_code: i64,
    /// Docker's sentence about it, such as `Up 3 days (healthy)`.
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    publishers: Option<Vec<Publisher>>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Publisher {
    #[serde(default)]
    published_port: u32,
}

impl Container {
    /// Whether it holds this port of the machine.
    #[must_use]
    pub fn publishes(&self, port: u16) -> bool {
        self.publishers
            .iter()
            .flatten()
            .any(|publisher| publisher.published_port == u32::from(port))
    }

    /// The ports of the machine it holds.
    #[must_use]
    pub fn ports(&self) -> BTreeSet<u16> {
        self.publishers
            .iter()
            .flatten()
            .filter_map(|publisher| u16::try_from(publisher.published_port).ok())
            .filter(|port| *port != 0)
            .collect()
    }

    /// The version part of the image: `1.4.0` of `registry:5000/shop:1.4.0@sha256:…`.
    #[must_use]
    pub fn version(&self) -> &str {
        let image = self.image.split('@').next().unwrap_or(&self.image);
        let name = image.rsplit('/').next().unwrap_or(image);
        name.split_once(':')
            .map_or("latest", |(_, version)| version)
    }
}

/// The volumes that belong to a project, also when nothing runs.
///
/// # Errors
/// Why Docker did not say.
pub fn volumes(machine: &dyn Machine, project: &str) -> Result<Vec<String>, String> {
    let filter = format!("label=com.docker.compose.project={project}");
    let output = machine
        .run(
            "docker",
            &["volume", "ls", "-q", "--filter", &filter],
            LIMIT,
        )
        .map_err(|error| error.to_string())?;
    if output.success {
        Ok(output.stdout.lines().map(ToOwned::to_owned).collect())
    } else {
        Err(output.stderr)
    }
}

/// How often Docker restarted each container since it was made. A container that is gone by now is
/// left out.
#[must_use]
pub fn restarts(machine: &dyn Machine, containers: &[&str]) -> Vec<(String, u64)> {
    if containers.is_empty() {
        return Vec::new();
    }
    let mut args = vec!["inspect", "--format", "{{.RestartCount}} {{.Name}}"];
    args.extend(containers);
    let Ok(output) = machine.run("docker", &args, LIMIT) else {
        return Vec::new();
    };
    output
        .stdout
        .lines()
        .filter_map(|line| {
            let (count, name) = line.split_once(' ')?;
            let name = name.strip_prefix('/').unwrap_or(name);
            Some((name.to_owned(), count.parse().ok()?))
        })
        .collect()
}

/// The Compose file after its settings are filled in. Only the parts used here are read, so the
/// values of the settings are dropped at once.
#[derive(Debug, Deserialize)]
pub struct Project {
    /// The name that Compose gives to everything of the stack.
    #[serde(default)]
    pub name: String,
    /// The services that take part, without those of a profile that is off.
    #[serde(default)]
    pub services: BTreeMap<String, ServiceSpec>,
    /// The networks, by their names in the file.
    #[serde(default)]
    pub networks: BTreeMap<String, NetworkSpec>,
}

/// One network of the Compose file.
#[derive(Debug, Default, Deserialize)]
pub struct NetworkSpec {
    /// The name Docker has for it.
    #[serde(default)]
    pub name: String,
    /// Made by somebody else: Compose only uses it.
    #[serde(default)]
    pub(crate) external: bool,
}

/// One service of the Compose file.
#[derive(Debug, Default, Deserialize)]
pub struct ServiceSpec {
    /// Image reference after resolving the stack's settings.
    pub(crate) image: Option<String>,
    /// The ports it opens on the machine.
    #[serde(default)]
    pub ports: Vec<Port>,
    #[serde(default)]
    depends_on: BTreeMap<String, Dependency>,
    /// `host`, `bridge`, `service:<name>` and so on; empty when the service has networks of the file.
    #[serde(default)]
    pub network_mode: String,
    /// Its networks, by their names in the file.
    #[serde(default)]
    pub networks: BTreeMap<String, Value>,
    /// The ports of its containers that the file names without opening them.
    #[serde(default)]
    pub expose: Vec<String>,
    #[serde(default)]
    healthcheck: Value,
}

impl ServiceSpec {
    /// Whether its containers say themselves how they are. A check that only its image has is not seen here.
    pub(crate) fn has_healthcheck(&self) -> bool {
        is_healthcheck(&self.healthcheck)
    }
}

/// Whether the `healthcheck` of a service in a Compose file asks anything.
pub(crate) fn is_healthcheck(value: &Value) -> bool {
    let test = value.get("test");
    let first = test.map(|test| test.get(0).unwrap_or(test));
    value.is_object()
        && value.get("disable").and_then(Value::as_bool) != Some(true)
        && first.and_then(Value::as_str) != Some("NONE")
}

/// A port a service opens on the machine.
#[derive(Debug, Deserialize)]
pub struct Port {
    /// The port inside the container.
    #[serde(default)]
    pub target: Option<u16>,
    /// The port, or a range such as `8000-8010`. Absent when Docker picks one.
    pub published: Option<String>,
    /// The address it listens on; every address when absent.
    pub host_ip: Option<String>,
    /// `tcp` or `udp`.
    #[serde(default)]
    pub protocol: String,
}

#[derive(Debug, Deserialize)]
struct Dependency {
    #[serde(default)]
    condition: String,
}

impl Project {
    /// Services others wait for until they have finished: they are meant to stop.
    #[must_use]
    pub fn finishing(&self) -> BTreeSet<&str> {
        self.services
            .values()
            .flat_map(|service| &service.depends_on)
            .filter(|(_, dependency)| dependency.condition == "service_completed_successfully")
            .map(|(name, _)| name.as_str())
            .collect()
    }
}

/// The override file Compose would read by itself beside a Compose file with a standard name. Naming
/// the file with `-f` turns that off, and an override can say which volume holds the live database.
fn override_file(file: &Path, machine: &dyn Machine) -> Option<PathBuf> {
    let standard = [
        "compose.yaml",
        "compose.yml",
        "docker-compose.yaml",
        "docker-compose.yml",
    ];
    if !standard.iter().any(|name| file.ends_with(name)) {
        return None;
    }
    [
        "compose.override.yaml",
        "compose.override.yml",
        "docker-compose.override.yaml",
        "docker-compose.override.yml",
    ]
    .iter()
    .map(|name| file.with_file_name(name))
    .find(|path| machine.exists(path))
}

/// A digest of an image, in the one form that is compared.
pub(crate) fn digest(text: &str) -> Option<String> {
    let number = text.strip_prefix("sha256:")?;
    (number.len() == 64 && number.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then(|| text.to_owned())
}

/// The digests in what Docker calls `RepoDigests`: under which a registry gave the image. This is the
/// digest of the whole index, and never the identifier that Docker itself gives an image.
pub(crate) fn repository_digests(names: &[String]) -> BTreeSet<String> {
    names
        .iter()
        .filter_map(|name| digest(name.split_once('@')?.1))
        .collect()
}

/// The digests of an image on this machine; none when it is not here or did not come from a registry.
pub(crate) fn digests(machine: &dyn Machine, image: &str) -> BTreeSet<String> {
    let args = [
        "image",
        "inspect",
        "--format",
        "{{json .RepoDigests}}",
        "--",
        image,
    ];
    let names: Option<Vec<String>> = machine
        .run("docker", &args, LIMIT)
        .ok()
        .filter(|output| output.success)
        // Docker writes `null` for an image without any.
        .and_then(|output| serde_json::from_str(&output.stdout).ok());
    repository_digests(&names.unwrap_or_default())
}

/// Fetches the image of one service.
///
/// # Errors
/// The message of Docker. It can hold values of settings.
pub(crate) fn pull(stack: &Stack, machine: &dyn Machine, service: &str) -> Result<(), String> {
    compose(stack, machine, &["pull", "--quiet", service], START_LIMIT).map(drop)
}

/// What `up` would do with networks, in Compose's words, without doing it.
///
/// # Errors
/// The message of Docker. It can hold values of settings.
pub(crate) fn would_up(stack: &Stack, machine: &dyn Machine) -> Result<String, String> {
    // Without `--no-start` the dry run waits for services to become healthy, for many minutes.
    let args = ["--dry-run", "up", "--no-start"];
    let output = compose_output(stack, machine, &args, LIMIT)?;
    if output.success {
        Ok(output.stdout + &output.stderr)
    } else {
        Err(output.stderr)
    }
}

/// Runs `docker compose` for the stack and gives its result, or its message when it fails.
fn compose(
    stack: &Stack,
    machine: &dyn Machine,
    args: &[&str],
    limit: Duration,
) -> Result<String, String> {
    let output = compose_output(stack, machine, args, limit)?;
    if output.success {
        Ok(output.stdout)
    } else {
        Err(output.stderr)
    }
}

fn compose_output(
    stack: &Stack,
    machine: &dyn Machine,
    args: &[&str],
    limit: Duration,
) -> Result<Output, String> {
    let file = stack.path(&stack.settings.compose_file);
    let file = file.to_string_lossy();
    let env_file = stack
        .settings
        .env_file
        .as_ref()
        .map(|path| stack.path(path));
    let env_file = env_file.as_ref().map(|path| path.to_string_lossy());
    let extra = override_file(&stack.path(&stack.settings.compose_file), machine);
    let extra = extra.as_ref().map(|path| path.to_string_lossy());
    let mut all = vec!["compose", "-f", &file];
    if let Some(extra) = &extra {
        all.extend(["-f", extra]);
    }
    if let Some(env_file) = &env_file {
        all.extend(["--env-file", env_file]);
    }
    all.extend(args);
    machine
        .run("docker", &all, limit)
        .map_err(|error| error.to_string())
}

/// The containers of the stack, also the stopped ones.
///
/// # Errors
/// The message of Docker, or why its answer cannot be read. It can hold values of settings.
pub fn containers(stack: &Stack, machine: &dyn Machine) -> Result<Vec<Container>, String> {
    listed(stack, machine, &["ps", "-a", "--format", "json"])
}

/// The same list with the full IDs needed to match a container to its log cursor.
pub(crate) fn log_containers(
    stack: &Stack,
    machine: &dyn Machine,
) -> Result<Vec<Container>, String> {
    listed(
        stack,
        machine,
        &["ps", "-a", "--no-trunc", "--format", "json"],
    )
}

fn listed(stack: &Stack, machine: &dyn Machine, args: &[&str]) -> Result<Vec<Container>, String> {
    parse_containers(&compose(stack, machine, args, LIMIT)?)
        .map_err(|error| format!("cannot read the answer of docker compose ps: {error}"))
}

/// The Compose file with its settings filled in.
///
/// # Errors
/// The message of Docker, or why its answer cannot be read. It can hold values of settings.
pub fn project(stack: &Stack, machine: &dyn Machine) -> Result<Project, String> {
    serde_json::from_str(&resolved(stack, machine)?)
        .map_err(|error| format!("cannot read the answer of docker compose config: {error}"))
}

/// The same as Compose writes it, with every value of the settings: it stays inside the program.
///
/// # Errors
/// The message of Docker. It can hold values of settings.
pub(crate) fn resolved(stack: &Stack, machine: &dyn Machine) -> Result<String, String> {
    compose(stack, machine, &["config", "--format", "json"], LIMIT)
}

/// The declared Compose model, before substituting variables or resolving service dotenv files.
/// The answer may still hold literal values from the Compose file and stays inside the program.
pub(crate) fn declarations(stack: &Stack, machine: &dyn Machine) -> Result<String, String> {
    compose(
        stack,
        machine,
        &[
            "--profile",
            "*",
            "config",
            "--format",
            "json",
            "--no-interpolate",
            "--no-env-resolution",
            "--no-path-resolution",
        ],
        LIMIT,
    )
}

/// The exact container IDs for a Compose project, refusing a project shared with another folder.
pub(crate) fn owned_container_ids(
    stack: &Stack,
    machine: &dyn Machine,
) -> Result<Vec<String>, String> {
    let project = project(stack, machine)?;
    let folder = stack
        .folder
        .to_str()
        .ok_or_else(|| "the app folder is not text".to_owned())?;
    let filter = format!("label=com.docker.compose.project={}", project.name);
    let rows = docker(
        machine,
        &[
            "ps",
            "-a",
            "--no-trunc",
            "--filter",
            &filter,
            "--format",
            r#"{{json .ID}}{{"\t"}}{{json (.Label "com.docker.compose.project.working_dir")}}"#,
        ],
        LIMIT,
    )?;
    if !rows.success {
        return Err(rows.stderr);
    }
    rows.stdout
        .lines()
        .map(|line| {
            let (id, owner) = line
                .split_once('\t')
                .ok_or("Docker returned an unreadable container")?;
            let owner: String =
                serde_json::from_str(owner).map_err(|_| "Docker returned no app folder")?;
            if owner != folder {
                return Err(
                    "the Compose project contains a container from another folder".to_owned(),
                );
            }
            let id: String =
                serde_json::from_str(id).map_err(|_| "Docker returned no container ID")?;
            if !full_id(&id) {
                return Err("Docker gave an invalid container ID".to_owned());
            }
            Ok(id)
        })
        .collect()
}

/// The label that Compose gives to everything of a project.
const PROJECT_LABEL: &str = "com.docker.compose.project";
/// The label that says which network of the Compose file a network is.
const NETWORK_LABEL: &str = "com.docker.compose.network";

/// A network that carries the label of this stack's Compose project.
#[derive(Debug)]
pub(crate) struct ProjectNetwork {
    /// The full ID, which is what a removal names.
    pub(crate) id: String,
    /// The name Docker has for it.
    pub(crate) name: String,
    /// Whether it is this stack's alone, and unused.
    pub(crate) state: NetworkState,
    /// The full IDs of the containers in it, running or not; empty unless it is `Attached`.
    pub(crate) attached: BTreeSet<String>,
    labels: BTreeMap<String, String>,
}

impl ProjectNetwork {
    /// Whether it carries this label, with any value.
    pub(crate) fn has_label(&self, label: &str) -> bool {
        self.labels.contains_key(label)
    }
}

/// What is known about a network that carries the project's label.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NetworkState {
    /// Compose made it for this stack, and no container is attached.
    Free,
    /// Compose made it for this stack, and a container, running or not, is attached.
    Attached,
    /// Nothing shows that Compose made it for this stack alone.
    Unproven,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct InspectedNetwork {
    id: String,
    name: String,
    labels: Option<BTreeMap<String, String>>,
    containers: Option<serde_json::Map<String, Value>>,
}

fn full_id(id: &str) -> bool {
    id.len() == 64 && id.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// The networks with the label of this stack's Compose project, each with what can be proven
/// about it.
///
/// A container says in a label which folder its Compose file is in. A network does not: its
/// labels name only the project and the network of the file. So a network counts as this stack's
/// only when every one of these holds: the project is named after the stack's own folder, as
/// Compose names it when the file gives no name; the network carries that project's label; its
/// other label names a network of this stack's Compose file that is not external; and Docker has
/// it under the name that file gives it. An external network, and one made by hand, fail at least
/// one of these and are `Unproven`, or carry no label of the project and are not listed at all.
///
/// # Errors
/// The message of Docker, or why its answer cannot be read. It can hold values of settings.
pub(crate) fn project_networks(
    stack: &Stack,
    machine: &dyn Machine,
) -> Result<Vec<ProjectNetwork>, String> {
    let project = project(stack, machine)?;
    let folder = stack.folder.file_name().and_then(|name| name.to_str());
    let own_project = !project.name.is_empty() && folder == Some(project.name.as_str());
    let filter = format!("label={PROJECT_LABEL}={}", project.name);
    let listed = docker(
        machine,
        &[
            "network",
            "ls",
            "--no-trunc",
            "--filter",
            &filter,
            "--format",
            "{{json .ID}}",
        ],
        LIMIT,
    )?;
    let mut networks = Vec::new();
    for line in listed.stdout.lines().filter(|line| !line.is_empty()) {
        let id: String = serde_json::from_str(line).map_err(|_| "Docker returned no network ID")?;
        if !full_id(&id) {
            return Err("Docker gave an invalid network ID".to_owned());
        }
        let inspected = docker(
            machine,
            &["network", "inspect", "--format", "{{json .}}", "--", &id],
            LIMIT,
        )?;
        let inspected: InspectedNetwork = serde_json::from_str(inspected.stdout.trim())
            .map_err(|_| "cannot read the answer of docker network inspect")?;
        if inspected.id != id {
            return Err("Docker described another network than the one asked for".to_owned());
        }
        let labels = inspected.labels.unwrap_or_default();
        // Read from the network itself, not believed from the filter of the list.
        let proven = own_project
            && labels.get(PROJECT_LABEL) == Some(&project.name)
            && labels
                .get(NETWORK_LABEL)
                .and_then(|key| project.networks.get(key))
                .is_some_and(|spec| !spec.external && spec.name == inspected.name);
        let mut attached = BTreeSet::new();
        if proven {
            attached.extend(inspected.containers.into_iter().flatten().map(|(id, _)| id));
            attached.extend(attached_containers(machine, &id)?);
        }
        let state = match (proven, attached.is_empty()) {
            (false, _) => NetworkState::Unproven,
            (true, false) => NetworkState::Attached,
            (true, true) => NetworkState::Free,
        };
        networks.push(ProjectNetwork {
            id,
            name: inspected.name,
            state,
            attached,
            labels,
        });
    }
    Ok(networks)
}

/// The containers in a network, also the stopped ones, which the network itself may not list.
fn attached_containers(machine: &dyn Machine, network: &str) -> Result<Vec<String>, String> {
    let filter = format!("network={network}");
    let rows = docker(
        machine,
        &[
            "ps",
            "-a",
            "--no-trunc",
            "--filter",
            &filter,
            "--format",
            "{{.ID}}",
        ],
        LIMIT,
    )?;
    Ok(rows
        .stdout
        .lines()
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect())
}

/// Removes one network by its full ID, without force.
///
/// # Errors
/// The message of Docker, as when a container joined it a moment before.
pub(crate) fn remove_network(machine: &dyn Machine, id: &str) -> Result<(), String> {
    docker(machine, &["network", "rm", "--", id], LIMIT).map(drop)
}

/// Starts the stack as its files describe it now.
///
/// # Errors
/// The message of Docker. It can hold values of settings.
pub fn up(stack: &Stack, machine: &dyn Machine) -> Result<(), String> {
    compose(stack, machine, &["up", "-d"], START_LIMIT).map(drop)
}

/// Starts one service and what it needs.
///
/// # Errors
/// The message of Docker. It can hold values of settings.
pub fn up_one(stack: &Stack, machine: &dyn Machine, service: &str) -> Result<(), String> {
    compose(stack, machine, &["up", "-d", service], START_LIMIT).map(drop)
}

/// Stops every container of the stack and keeps them.
///
/// # Errors
/// The message of Docker. It can hold values of settings.
pub fn stop(stack: &Stack, machine: &dyn Machine) -> Result<(), String> {
    compose(stack, machine, &["stop"], STOP_LIMIT).map(drop)
}

/// Stops one container and removes it. Its volumes stay.
///
/// # Errors
/// The message of Docker.
pub(crate) fn remove_container(machine: &dyn Machine, container: &str) -> Result<(), String> {
    control(machine, "stop", container)?;
    control(machine, "rm", container)
}

/// Runs `docker start`, `stop` or `restart` for one container.
///
/// # Errors
/// The message of Docker.
pub fn control(machine: &dyn Machine, verb: &str, container: &str) -> Result<(), String> {
    docker(machine, &[verb, container], STOP_LIMIT).map(drop)
}

fn docker(machine: &dyn Machine, args: &[&str], limit: Duration) -> Result<Output, String> {
    let output = machine
        .run("docker", args, limit)
        .map_err(|error| error.to_string())?;
    if output.success {
        Ok(output)
    } else {
        Err(output.stderr)
    }
}

/// What a container uses now.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all(deserialize = "PascalCase", serialize = "snake_case"))]
pub struct Usage {
    /// The container.
    pub name: String,
    /// The processor, such as `0.07%` of one core.
    #[serde(rename(deserialize = "CPUPerc"))]
    pub cpu: String,
    /// The memory and its limit, such as `21MiB / 7.6GiB`.
    #[serde(rename(deserialize = "MemUsage"))]
    pub memory: String,
}

/// What these running containers use. Docker measures for about two seconds.
///
/// # Errors
/// The message of Docker, or why its answer cannot be read.
pub fn usage(machine: &dyn Machine, containers: &[&str]) -> Result<Vec<Usage>, String> {
    if containers.is_empty() {
        return Ok(Vec::new());
    }
    let mut args = vec!["stats", "--no-stream", "--format", "{{json .}}"];
    args.extend(containers);
    docker(machine, &args, LIMIT)?
        .stdout
        .lines()
        .map(|line| {
            serde_json::from_str(line)
                .map_err(|error| format!("cannot read the answer of docker stats: {error}"))
        })
        .collect()
}

/// The last lines a container wrote, oldest first, each with its time in front; none from before `since`,
/// which Docker takes as seconds since 1970 or as a time of its own. They can hold values of settings.
///
/// # Errors
/// The message of Docker.
pub fn logs(
    machine: &dyn Machine,
    container: &str,
    lines: u32,
    since: Option<&str>,
) -> Result<Vec<String>, String> {
    let lines = lines.to_string();
    let mut args = vec!["logs", "--timestamps", "--tail", &lines];
    args.extend(since.into_iter().flat_map(|since| ["--since", since]));
    args.push(container);
    let output = docker(machine, &args, LIMIT)?;
    let mut all: Vec<String> = output
        .stdout
        .lines()
        .chain(output.stderr.lines())
        .map(ToOwned::to_owned)
        .collect();
    // A program writes to two streams; the times, all of one length, put them back in order.
    all.sort_by(|a, b| a.split(' ').next().cmp(&b.split(' ').next()));
    Ok(all)
}

/// Read a bounded batch without exposing Docker's raw output to the caller on failure.
pub(crate) fn log_window(
    machine: &dyn Machine,
    container: &str,
    since: &str,
    until: &str,
    tail: &str,
) -> Result<Output, String> {
    docker(
        machine,
        &[
            "logs",
            "--timestamps",
            "--since",
            since,
            "--until",
            until,
            "--tail",
            tail,
            "--",
            container,
        ],
        LIMIT,
    )
}

/// Compose writes one object per line; before version 2.21 it wrote one list.
fn parse_containers(text: &str) -> Result<Vec<Container>, serde_json::Error> {
    if text.trim_start().starts_with('[') {
        return serde_json::from_str(text);
    }
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .map(serde_json::from_str)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const APP: &str = r#"{"Name":"shop-app-1","Service":"app","Image":"registry:5000/shop:1.4.0@sha256:ab","State":"running","Health":"healthy","ExitCode":0,"Status":"Up 3 days (healthy)","Publishers":[{"URL":"0.0.0.0","TargetPort":8000,"PublishedPort":8080,"Protocol":"tcp"}]}"#;
    const JOBS: &str = r#"{"Name":"shop-jobs-1","Service":"jobs","Image":"shop","State":"exited","ExitCode":1,"Publishers":null}"#;

    #[test]
    fn reads_both_forms_of_the_answer() {
        for text in [format!("{APP}\n{JOBS}\n"), format!("[{APP},{JOBS}]")] {
            let containers = parse_containers(&text).unwrap();
            assert_eq!(containers.len(), 2);
            assert_eq!(containers[0].version(), "1.4.0");
            assert_eq!(containers[1].version(), "latest");
            assert!(containers[0].publishes(8080));
            assert!(!containers[1].publishes(8080));
        }
        assert!(parse_containers("").unwrap().is_empty());
        assert!(parse_containers("not json").is_err());
    }

    #[test]
    fn knows_which_services_are_meant_to_stop() {
        let project: Project = serde_json::from_str(
            r#"{"name":"shop","services":{
                "app":{"image":"shop","depends_on":{"init":{"condition":"service_completed_successfully","required":true},"db":{"condition":"service_healthy"}}},
                "init":{}}}"#,
        )
        .unwrap();
        assert_eq!(
            project.finishing().into_iter().collect::<Vec<_>>(),
            ["init"]
        );
    }
}
