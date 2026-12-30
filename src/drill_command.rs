//! Command line and repeat schedule for restore drills.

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
            let result = restore_drill::run(
                &stack,
                &machine,
                Asker::at_terminal(&machine),
                &mut |line| println!("{line}"),
            );
            let time = time::utc(machine.now());
            match &result {
                Ok(Some(backup)) => print(&format!(
                    "\n{time}  The backup {backup} was put back in a copy and passed every step. The copy is removed.\n"
                ))?,
                Ok(None) => print(&format!("{time}  Isolated catalogue restore verified.\n"))?,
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
