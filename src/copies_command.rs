//! The command line of `orcargo copies`: the backups in S3 storage.

use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{bail, Context as _};
use clap::Subcommand;
use orcargo::asker::Asker;
use orcargo::copies::{self, Copy, CopyError, Sent};

use crate::panel_command::size;
use crate::{open, print, Place};

#[derive(Subcommand)]
pub(crate) enum Action {
    /// Make the repository in the storage, or use the one that is there. Do this once
    Init {
        /// For a catalogue app: the file with the storage and its keys, which is then kept with the app
        #[arg(long, value_name = "FILE")]
        env_file: Option<PathBuf>,
        #[command(flatten)]
        place: Place,
    },
    /// Send the backups now. After that every good backup is sent by itself
    Send(Place),
    /// Which copies are in the storage. Changes nothing
    List(Place),
    /// Bring the backups of a copy back into their folder. What is there already stays
    Fetch {
        /// The name of the copy, as `orcargo copies list` shows it; otherwise the newest
        copy: Option<String>,
        #[command(flatten)]
        place: Place,
    },
}

pub(crate) fn run(action: Action) -> anyhow::Result<ExitCode> {
    match action {
        Action::Init { env_file, place } => {
            let (stack, machine) = open(&place)?;
            let file = env_file
                .map(|file| std::path::absolute(&file))
                .transpose()?;
            let set = stack.settings.backup.as_ref();
            let set = set.and_then(|backup| backup.copy.as_ref());
            let named = set.map(|copy| stack.path(&copy.env_file));
            if let Some(path) = file.as_ref().or(named.as_ref()) {
                private(path)?;
            }
            let new = copies::init(&stack, &machine, file.as_deref())?;
            print(&prepared(
                new,
                "Send the first copy with `orcargo copies send`.",
            ))?;
        }
        Action::Send(place) => {
            let (stack, machine) = open(&place)?;
            match copies::send(&stack, &machine, Asker::at_terminal(&machine)) {
                Ok(sent) => print(&told(&sent))?,
                Err(error) => return failed(error),
            }
        }
        Action::List(place) => {
            let (stack, machine) = open(&place)?;
            let found = copies::list(&stack, &machine)?;
            if found.is_empty() {
                print("No copy of this stack is in the storage yet.\n")?;
            }
            print(&listed(&found))?;
        }
        Action::Fetch { copy, place } => {
            let (stack, machine) = open(&place)?;
            let mut broken = None;
            let fetched = copies::fetch(&stack, &machine, copy.as_deref(), &mut |line| {
                if let Err(error) = print(&format!("  {line}\n")) {
                    broken.get_or_insert(error);
                }
            });
            match fetched {
                Ok(copy) => print(&format!(
                    "The backups of the copy {} are there. `kept` means that a file of this name was there already and was not looked at.\n",
                    copy.short()
                ))?,
                Err(error) => return failed(error),
            }
            if let Some(error) = broken {
                return Err(error);
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// The file holds keys, so nobody else may read it.
pub(crate) fn private(path: &Path) -> anyhow::Result<()> {
    let found =
        std::fs::metadata(path).with_context(|| format!("cannot read {}", path.display()))?;
    if found.mode() & 0o077 != 0 {
        bail!(
            "other accounts can read the keys in it; make the file yours alone: chmod 600 {}",
            path.display()
        );
    }
    Ok(())
}

pub(crate) fn prepared(new: bool, next: &str) -> String {
    let repository = if new {
        "The repository is made."
    } else {
        "The repository was there already and opens."
    };
    format!(
        "{repository} {next}\n\nWithout the passphrase in RESTIC_PASSWORD nobody can open the copies, also not \
         you. Keep it somewhere else than on this machine.\n"
    )
}

pub(crate) fn listed(copies: &[Copy]) -> String {
    let lines: Vec<String> = copies
        .iter()
        .map(|copy| {
            let held = copy.summary.as_ref().map_or_else(String::new, |held| {
                format!("  {}, {}", files(held.files), size(held.bytes))
            });
            format!("{}  {} UTC{held}\n", copy.short(), copy.shown_time())
        })
        .collect();
    lines.concat()
}

/// What did not work is 1; what could not even begin is told like every other error.
pub(crate) fn failed(error: CopyError) -> anyhow::Result<ExitCode> {
    match error {
        CopyError::Broken(_) | CopyError::Refused(_) | CopyError::Empty(_) => {
            eprintln!("orcargo: {error}");
            Ok(ExitCode::from(1))
        }
        error => Err(error.into()),
    }
}

fn files(number: u64) -> String {
    if number == 1 {
        "1 file".to_owned()
    } else {
        format!("{number} files")
    }
}

/// What a person is told about a copy that was sent.
pub(crate) fn told(sent: &Sent) -> String {
    format!(
        "Copied to the storage: {}, {}, of which {} were new.\n",
        files(sent.files),
        size(sent.bytes),
        size(sent.new_bytes)
    )
}
