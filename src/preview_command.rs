//! Command line for GitHub pull request previews.

use std::num::{NonZeroU16, NonZeroU64};
use std::path::PathBuf;
use std::process::ExitCode;

use clap::Subcommand;
use orcargo::{machine::Local, preview};

use crate::print;

#[derive(Subcommand)]
pub(super) enum Command {
    /// Verify an open same-repository GitHub pull request and print its current head
    Verify {
        /// GitHub repository as owner/name
        repository: String,
        /// Pull request number
        number: NonZeroU64,
    },
    /// Start or update a loopback preview of this pull request's attested image
    Start {
        /// GitHub repository as owner/name
        repository: String,
        /// Pull request number
        number: NonZeroU64,
        /// Private directory reserved for previews of this repository
        #[arg(long)]
        directory: PathBuf,
        /// Image with a sha256 digest and GitHub build provenance for the open PR's head
        #[arg(long)]
        image: String,
        /// TCP port inside the image
        #[arg(long)]
        port: NonZeroU16,
    },
    /// Remove the preview once GitHub reports the pull request is closed
    Close {
        /// GitHub repository as owner/name
        repository: String,
        /// Pull request number
        number: NonZeroU64,
        /// Private directory reserved for previews of this repository
        #[arg(long)]
        directory: PathBuf,
    },
}

impl Command {
    pub(super) fn run(self) -> anyhow::Result<ExitCode> {
        let machine = Local::new(std::env::current_dir()?);
        match self {
            Self::Verify { repository, number } => {
                let source = preview::verify(&machine, &repository.parse()?, number)?;
                print(&(serde_json::to_string_pretty(&source)? + "\n"))?;
            }
            Self::Start {
                repository,
                number,
                directory,
                image,
                port,
            } => {
                let repository = repository.parse()?;
                let previews = preview::Previews::open(&directory, &machine, &repository)?;
                print(&(previews.start(number, &image.parse()?, port)? + "\n"))?;
            }
            Self::Close {
                repository,
                number,
                directory,
            } => {
                preview::Previews::open(&directory, &machine, &repository.parse()?)?
                    .close(number)?;
            }
        }
        Ok(ExitCode::SUCCESS)
    }
}
