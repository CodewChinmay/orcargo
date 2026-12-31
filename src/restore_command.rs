//! `orcargo backups`, `orcargo versions` and `orcargo restore`: which backups and versions are there, and putting the data
//! back to one.

use std::process::ExitCode;

use clap::Args;
use orcargo::restore_points::{self, BackupName};
use orcargo::update::{self, Wish};
use orcargo::versions;

use crate::{change, in_color, open, print, Act, Look};

/// `orcargo backups`: those that are there.
pub(crate) fn list(options: &Look) -> anyhow::Result<ExitCode> {
    let (stack, machine) = open(&options.place)?;
    let list = restore_points::list(&stack, &machine)?;
    if options.json {
        print(&(serde_json::to_string_pretty(&list)? + "\n"))?;
    } else {
        print(&list.text(in_color()))?;
    }
    Ok(ExitCode::SUCCESS)
}

/// `orcargo versions`: those that the app can go back to.
pub(crate) fn versions(options: &Look) -> anyhow::Result<ExitCode> {
    let (stack, machine) = open(&options.place)?;
    let list = versions::list(&stack, &machine)?;
    if options.json {
        print(&(serde_json::to_string_pretty(&list)? + "\n"))?;
    } else {
        print(&list.text(in_color()))?;
    }
    Ok(ExitCode::SUCCESS)
}

#[derive(Args)]
pub(crate) struct Options {
    /// The name of the backup, as `orcargo backups` shows it
    backup: BackupName,
    /// Restore also when no backup can be made first; everything newer is lost for good
    #[arg(long)]
    without_backup: bool,
    #[command(flatten)]
    act: Act,
}

impl Options {
    pub(crate) fn run(&self) -> anyhow::Result<ExitCode> {
        change(&self.act, |stack, machine, terminal| {
            let wish = Wish {
                backup: &self.backup,
                made: None,
                typed: None,
                without_backup: self.without_backup,
            };
            update::restore_to(stack, machine, terminal, &wish)
        })
    }
}
