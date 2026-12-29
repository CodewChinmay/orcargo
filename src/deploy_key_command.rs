//! The command line of `orcargo deploy-key`, and what SSH runs for such a key.

use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::Context as _;
use clap::Args;
use orcargo::deploy::DeployError;
use orcargo::deploy_key::{self, KeyError, KeyName, PublicKey, Request};
use orcargo::service;

use crate::{open, print, show_status, Look, Place, Terminal};

/// A public key is a short line.
const LONGEST: u64 = 16 * 1024;

#[derive(Args)]
pub(super) struct Options {
    /// The name of the key in the history, such as ci
    name: KeyName,
    /// The file with the public key, such as ci.pub, or - to read standard input
    public_key: PathBuf,
    #[command(flatten)]
    place: Place,
}

impl Options {
    pub(super) fn run(self) -> anyhow::Result<ExitCode> {
        let (stack, machine) = open(&self.place)?;
        let mut text = String::new();
        let read = if self.public_key == Path::new("-") {
            std::io::stdin().take(LONGEST).read_to_string(&mut text)
        } else {
            std::fs::File::open(&self.public_key)
                .and_then(|file| file.take(LONGEST).read_to_string(&mut text))
        };
        read.with_context(|| format!("cannot read {}", self.public_key.display()))?;
        let key: PublicKey = text.parse()?;
        let program = std::env::current_exe().context("cannot tell where this orcargo is")?;
        let program = service::lasting(&machine, &program);
        let line = deploy_key::line(&stack, &program, &self.name, &key)?;
        // Only the line itself goes to the output, so that it can be added to the file.
        eprintln!(
            "Nothing was changed. Add this line to ~/.ssh/authorized_keys of the user that deploys here. The key can then only \
             look at {}, {}, and move it to another version. It must not stand there a second time without these limits.",
            stack.name, stack.environment
        );
        print(&(line + "\n"))?;
        Ok(ExitCode::SUCCESS)
    }
}

/// What SSH starts for a key that is bound to one environment.
#[derive(Args)]
pub(super) struct Answer {
    #[arg(long)]
    name: KeyName,
    #[command(flatten)]
    place: Place,
}

impl Answer {
    pub(super) fn run(self) -> anyhow::Result<ExitCode> {
        // A text that is not UTF-8 is no request either.
        let asked = std::env::var("SSH_ORIGINAL_COMMAND").map_err(|_| KeyError::Request)?;
        let request: Request = asked.parse()?;
        let place = self.place;
        if let Request::Status { json } = request {
            return show_status(&Look { place, json });
        }
        let (stack, machine) = open(&place)?;
        let mut terminal = Terminal::new(true, &machine);
        let result = match &request {
            Request::Update { version, files } => {
                let program =
                    std::env::current_exe().context("cannot tell where this orcargo is")?;
                let wanted = (version, files.as_ref());
                deploy_key::update(
                    &stack,
                    &machine,
                    &program,
                    &self.name,
                    wanted,
                    &mut terminal,
                )
            }
            _ => deploy_key::follow(&stack, &machine, &mut terminal),
        };
        match result {
            Err(KeyError::Deploy(error @ (DeployError::Failed(_) | DeployError::Lost))) => {
                eprintln!("\norcargo: {error}");
                Ok(ExitCode::from(1))
            }
            result => Ok(result.map(|()| ExitCode::SUCCESS)?),
        }
    }
}
