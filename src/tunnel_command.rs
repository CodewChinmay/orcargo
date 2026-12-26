//! Command line for the two ends of an SSH tunnel.

use std::num::NonZeroU16;
use std::process::ExitCode;

use clap::Args;
use orcargo::tunnel;

use crate::{open, print, Place};

#[derive(Args)]
pub(super) struct Open {
    /// Compose service
    service: String,
    /// TCP port inside the service
    #[arg(long)]
    port: NonZeroU16,
    /// Local TCP port on 127.0.0.1
    #[arg(long)]
    local_port: NonZeroU16,
    /// SSH address or SSH host alias, overriding the settings file
    #[arg(long)]
    server: Option<String>,
    /// Docker bridge network when the service uses several
    #[arg(long)]
    network: Option<String>,
    #[command(flatten)]
    place: Place,
}

impl Open {
    pub(super) fn run(self) -> anyhow::Result<ExitCode> {
        let (stack, machine) = open(&self.place)?;
        let forward = tunnel::Forward {
            service: &self.service,
            network: self.network.as_deref(),
            port: self.port,
            local_port: self.local_port,
        };
        tunnel::open(
            &stack,
            &machine,
            self.server.as_deref(),
            &forward,
            &mut |line| {
                eprintln!("{line}");
            },
        )?;
        Ok(ExitCode::SUCCESS)
    }
}

#[derive(Args)]
pub(super) struct Endpoint {
    service: String,
    #[arg(long)]
    network: Option<String>,
    #[command(flatten)]
    place: Place,
}

impl Endpoint {
    pub(super) fn run(self) -> anyhow::Result<ExitCode> {
        let (stack, machine) = open(&self.place)?;
        let address = tunnel::endpoint(&stack, &machine, &self.service, self.network.as_deref())?;
        print(&format!("{address}\n"))?;
        Ok(ExitCode::SUCCESS)
    }
}
