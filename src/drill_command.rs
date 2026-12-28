//! Command line and repeat schedule for catalogue restore drills.

use std::process::ExitCode;

use clap::Args;
use orcargo::asker::Asker;
use orcargo::machine::Machine as _;
use orcargo::{restore_drill, time, units::Length};

use crate::{open, print, Place};

#[derive(Args)]
pub(super) struct Options {
    #[command(flatten)]
    place: Place,
    /// Repeat the drill at this interval (for example, 7d)
    #[arg(long)]
    every: Option<Length>,
}

impl Options {
    pub(super) fn run(self) -> anyhow::Result<ExitCode> {
        if self.every.is_some_and(|every| every.0.is_zero()) {
            anyhow::bail!("the restore drill interval must be positive");
        }
        loop {
            let (stack, machine) = open(&self.place)?;
            let result = restore_drill::run(&stack, &machine, Asker::at_terminal(&machine));
            let time = time::utc(machine.now());
            match &result {
                Ok(()) => print(&format!("{time}  Isolated catalogue restore verified.\n"))?,
                Err(error) => eprintln!("{time}  Restore drill failed: {error}"),
            }
            let Some(every) = self.every else {
                return Ok(if result.is_ok() {
                    ExitCode::SUCCESS
                } else {
                    ExitCode::from(1)
                });
            };
            machine.wait(every.0);
        }
    }
}
