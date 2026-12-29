//! The command line of `orcargo hold`.

use std::process::ExitCode;

use clap::Args;
use orcargo::asker::Asker;
use orcargo::config::{self, ConfigError};
use orcargo::deploy::Server;
use orcargo::hold;
use orcargo::machine::Local;
use orcargo::rules::{Reason, Verdict};
use orcargo::version::Version;

use crate::{open, print, settings_path, Place};

#[derive(Args)]
pub(super) struct Options {
    /// Why no release may change the stack from now on; without it, only whether releases are held
    #[arg(conflicts_with_all = ["end", "for_version"])]
    reason: Option<Reason>,
    /// Let releases change the stack again
    #[arg(long)]
    end: bool,
    /// What speaks against this version now
    #[arg(long = "for", value_name = "VERSION", conflicts_with = "end")]
    for_version: Option<Version>,
    /// From a laptop: do this on the server
    #[arg(long)]
    server: bool,
    /// The result as JSON
    #[arg(long)]
    json: bool,
    #[command(flatten)]
    place: Place,
}

impl Options {
    pub(super) fn run(self) -> anyhow::Result<ExitCode> {
        let verdict = if self.server {
            let (stack, machine) = open(&self.place)?;
            let version = self.for_version.as_ref();
            Server::new(&stack, &machine, None)?.hold(self.reason.as_ref(), self.end, version)?
        } else {
            self.here()?
        };
        if self.json {
            print(&(serde_json::to_string_pretty(&verdict)? + "\n"))?;
        } else {
            print(&verdict.text())?;
        }
        Ok(ExitCode::from(u8::from(!verdict.refusals.is_empty())))
    }

    fn here(&self) -> anyhow::Result<Verdict> {
        let path = settings_path(&self.place)?;
        let stack = match config::load(&path, self.place.env.as_deref()) {
            // An environment that a release will bring has no rules yet.
            Err(ConfigError::UnknownEnvironment { .. }) if self.for_version.is_some() => {
                return Ok(Verdict {
                    format: Verdict::FORMAT,
                    hold: None,
                    refusals: Vec::new(),
                });
            }
            stack => stack?,
        };
        let machine = Local::new(stack.folder.clone());
        if let Some(reason) = &self.reason {
            hold::start(
                &stack,
                &machine,
                Asker::at_terminal(&machine),
                reason.clone(),
            )?;
        } else if self.end {
            hold::end(&stack, &machine, Asker::at_terminal(&machine))?;
        }
        Ok(hold::look(&stack, &machine, self.for_version.as_ref())?)
    }
}
