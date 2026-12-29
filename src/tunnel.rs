//! Find a private service on a Linux Docker host without publishing its port.

use std::collections::BTreeMap;
use std::net::Ipv4Addr;
use std::num::NonZeroU16;
use std::time::Duration;

use serde::Deserialize;
use thiserror::Error;

use crate::compose;
use crate::config::Stack;
use crate::deploy::quoted;
use crate::machine::{Machine, RunError};
use crate::probe;
use crate::settings::Settings;

const LIMIT: Duration = Duration::from_secs(15);
const SSH: &[&str] = &[
    "-o",
    "ConnectTimeout=15",
    "-o",
    "BatchMode=yes",
    "-o",
    "StrictHostKeyChecking=yes",
    "-o",
    "ControlMaster=no",
    "-o",
    "ControlPath=none",
    "-o",
    "ForwardAgent=no",
    "-o",
    "ForwardX11=no",
];

/// The service and ports for one local forward.
pub struct Forward<'a> {
    /// The Compose service.
    pub service: &'a str,
    /// The Docker network, when there is more than one bridge.
    pub network: Option<&'a str>,
    /// TCP port inside the service.
    pub port: NonZeroU16,
    /// Local loopback TCP port.
    pub local_port: NonZeroU16,
}

/// Why the private forward could not run.
#[derive(Debug, Error)]
pub enum TunnelError {
    /// No SSH destination or remote deployment folder.
    #[error("set server.folder and a valid SSH address in the settings, or supply --server for the address")]
    Server,
    /// No valid way to refer to the settings file on the SSH host.
    #[error("the settings file needs a UTF-8 name")]
    File,
    /// The host did not return a service IP.
    #[error("cannot resolve the remote service: {0}")]
    Endpoint(String),
    /// OpenSSH reported a failure.
    #[error("the SSH tunnel failed")]
    Forward,
    /// OpenSSH could not be run.
    #[error(transparent)]
    Program(#[from] RunError),
}

/// Resolve on the deployment server, then keep one SSH forward open in the foreground.
///
/// # Errors
/// If the server, service or local forward cannot be used.
pub fn open(
    stack: &Stack,
    machine: &dyn Machine,
    address: Option<&str>,
    forward: &Forward<'_>,
    show: &mut dyn FnMut(&str),
) -> Result<(), TunnelError> {
    let server = stack.settings.server.as_ref().ok_or(TunnelError::Server)?;
    let address = address
        .or(server.address.as_deref())
        .filter(|address| {
            !address.is_empty()
                && !address.starts_with('-')
                && !address.chars().any(|c| c.is_whitespace() || c.is_control())
        })
        .ok_or(TunnelError::Server)?;
    let file = stack
        .file
        .file_name()
        .and_then(std::ffi::OsStr::to_str)
        .ok_or(TunnelError::File)?;
    let network = forward.network.map_or_else(String::new, |network| {
        format!(" --network={}", quoted(network))
    });
    let command = format!(
        r#"cd {} || exit 1; program=orcargo; if [ -x ./.orcargo/orcargo ]; then program=./.orcargo/orcargo; fi; exec "$program" tunnel-endpoint --file={} --env={}{} -- {}"#,
        quoted(&server.folder),
        quoted(file),
        quoted(&stack.environment),
        network,
        quoted(forward.service),
    );
    let mut args = SSH.to_vec();
    args.extend(["-o", "ClearAllForwardings=yes", "--", address, &command]);
    let answer = machine.run("ssh", &args, Duration::from_secs(45))?;
    if !answer.success {
        return Err(TunnelError::Endpoint(probe::message_of(
            &Settings::default(),
            &answer.stderr,
        )));
    }
    let ip = answer.stdout.trim().parse::<Ipv4Addr>().map_err(|_| {
        TunnelError::Endpoint("the SSH host did not return one IPv4 address".to_owned())
    })?;
    show(&format!(
        "Opening SSH tunnel on 127.0.0.1:{}. Press Ctrl-C to close it.",
        forward.local_port
    ));
    let mapping = format!("127.0.0.1:{}:{ip}:{}", forward.local_port, forward.port);
    let mut args = SSH.to_vec();
    args.extend([
        "-N",
        "-T",
        "-o",
        "ExitOnForwardFailure=yes",
        "-o",
        "ForkAfterAuthentication=no",
        "-o",
        "ServerAliveInterval=15",
        "-o",
        "ServerAliveCountMax=3",
        "-L",
        &mapping,
        "--",
        address,
    ]);
    let line = args
        .iter()
        .map(|arg| quoted(arg))
        .collect::<Vec<_>>()
        .join(" ");
    if machine.step(&format!("exec ssh {line}"), &[], &mut |line| {
        show(&probe::message_of(&Settings::default(), line));
    })? {
        Ok(())
    } else {
        Err(TunnelError::Forward)
    }
}

#[derive(Deserialize)]
struct Container {
    service: String,
    one_off: String,
    running: bool,
    networks: BTreeMap<String, Attachment>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Attachment {
    #[serde(rename = "IPAddress")]
    address: String,
    #[serde(rename = "NetworkID")]
    network_id: String,
}

/// Why Docker could not identify one private service address.
#[derive(Debug, Error)]
pub enum EndpointError {
    /// The deployment host is not Linux.
    #[error("the database tunnel needs a Linux Docker host")]
    Host,
    /// Docker could not report the stack and its containers.
    #[error("Docker could not verify the containers for this stack")]
    Docker,
    /// The request did not identify exactly one running container.
    #[error("the service must have exactly one running container")]
    Container,
    /// The container is attached to no suitable Docker network or several of them.
    #[error("the service must have one IPv4 address on a bridge network; use a network name to disambiguate")]
    Network,
}

/// Resolve the container of a running Compose service on a selected bridge network.
///
/// # Errors
/// When the stack, container or network cannot be identified unambiguously.
pub fn endpoint(
    stack: &Stack,
    machine: &dyn Machine,
    service: &str,
    network: Option<&str>,
) -> Result<Ipv4Addr, EndpointError> {
    let os = machine
        .run("uname", &["-s"], LIMIT)
        .map_err(|_| EndpointError::Host)?;
    if !os.success || os.stdout.trim() != "Linux" {
        return Err(EndpointError::Host);
    }
    let ids = compose::owned_container_ids(stack, machine).map_err(|_| EndpointError::Docker)?;
    if ids.is_empty() {
        return Err(EndpointError::Container);
    }
    let template = r#"{"service":{{json (index .Config.Labels "com.docker.compose.service")}},"one_off":{{json (index .Config.Labels "com.docker.compose.oneoff")}},"running":{{json .State.Running}},"networks":{{json .NetworkSettings.Networks}}}"#;
    let mut args = vec!["inspect", "--type", "container", "--format", template, "--"];
    args.extend(ids.iter().map(String::as_str));
    let answer = docker(machine, &args)?;
    let containers = answer
        .lines()
        .map(serde_json::from_str::<Container>)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| EndpointError::Docker)?;
    if containers.len() != ids.len() {
        return Err(EndpointError::Docker);
    }
    let mut matching = containers.into_iter().filter(|container| {
        container.running
            && container.service == service
            && container.one_off.eq_ignore_ascii_case("false")
    });
    let container = matching.next().ok_or(EndpointError::Container)?;
    if matching.next().is_some() {
        return Err(EndpointError::Container);
    }
    let mut bridges = Vec::new();
    for (name, attachment) in container.networks {
        if network.is_some_and(|network| network != name) {
            continue;
        }
        let Ok(address) = attachment.address.parse::<Ipv4Addr>() else {
            continue;
        };
        let id = attachment.network_id;
        if id.len() != 64 || !id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(EndpointError::Docker);
        }
        let driver = docker(
            machine,
            &["network", "inspect", "--format", "{{.Driver}}", "--", &id],
        )?;
        if driver.trim() == "bridge" && !address.is_loopback() && !address.is_unspecified() {
            bridges.push(address);
        }
    }
    match bridges.as_slice() {
        [address] => Ok(*address),
        _ => Err(EndpointError::Network),
    }
}

fn docker(machine: &dyn Machine, args: &[&str]) -> Result<String, EndpointError> {
    let output = machine
        .run("docker", args, LIMIT)
        .map_err(|_| EndpointError::Docker)?;
    if output.success {
        Ok(output.stdout)
    } else {
        Err(EndpointError::Docker)
    }
}
