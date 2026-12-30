//! The command line of `orcargo panel`: a backup of the panel itself, and putting one back.

use std::io::{IsTerminal as _, Read as _, Write as _};
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{bail, Context as _};
use clap::Subcommand;
use orcargo::machine::Machine as _;
use orcargo::panel_backup::{self, Contents};
use orcargo::secret::Secret;
use orcargo::store;
use orcargo::time::utc;
use orcargo::units::Bytes;
use rustix::termios::{tcgetattr, tcsetattr, LocalModes, OptionalActions, Termios};

use super::{print, this_machine};

#[derive(Subcommand)]
pub(crate) enum Action {
    /// Write the accounts, the list, the key and the files of the apps into one sealed file. The panel may run
    Backup {
        /// The folder for the new file, better on another disk
        folder: PathBuf,
        /// A file with the passphrase in its first line, for a schedule; without it you are asked
        #[arg(long, value_name = "FILE")]
        passphrase_file: Option<PathBuf>,
    },
    /// Put the panel back from such a file, where no panel is. Nothing is written over
    Restore {
        /// A file that `orcargo panel backup` wrote
        file: PathBuf,
        /// Only look whether it opens and is whole, and what it holds; nothing is put back
        #[arg(long)]
        check: bool,
        /// A file with the passphrase in its first line; without it you are asked
        #[arg(long, value_name = "FILE")]
        passphrase_file: Option<PathBuf>,
    },
}

pub(crate) fn run(action: Action) -> anyhow::Result<ExitCode> {
    let data = store::data_folder_here()?;
    match action {
        Action::Backup {
            folder,
            passphrase_file,
        } => {
            let passphrase = match &passphrase_file {
                Some(file) => from_file(file)?,
                None => chosen()?,
            };
            let made = panel_backup::make(&data, &folder, &passphrase, this_machine().now())?;
            print(&format!(
                "Wrote {} ({}), and opened it again to prove it.\n{}",
                made.path.display(),
                size(made.bytes),
                described(&made.contents)
            ))?;
            if !made.archives.is_empty() {
                print("\nThe data of the apps is NOT in it. Copy these folders too:\n")?;
                for folder in &made.archives {
                    print(&format!("  {}\n", folder.display()))?;
                }
            }
            print("\nWithout the passphrase nobody can open the file, also not you. Keep it somewhere else.\n")?;
        }
        Action::Restore {
            file,
            check,
            passphrase_file,
        } => {
            let passphrase = match &passphrase_file {
                Some(file) => from_file(file)?,
                None => asked("Passphrase: ")?,
            };
            let backup = panel_backup::open(&file, &passphrase)?;
            let about = described(&backup.contents);
            if check {
                print(&format!(
                    "{} is whole. Nothing was put back.\n{about}",
                    file.display()
                ))?;
                return Ok(ExitCode::SUCCESS);
            }
            let contents = backup.put_back(&data)?;
            print(&format!(
                "The panel is back in {}.\n{about}\n\
                 Everybody is signed out. People, their roles and the keys for programs are as they were at {}: look \
                 whether somebody is back who was removed since.\n",
                data.display(),
                utc(contents.made)
            ))?;
            if contents.apps > 0 {
                print(
                    "The containers and the data of the apps are not in a backup of the panel. On a new machine, start each \
                     app, then put its data back.\n",
                )?;
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// A length for a person; most of these files are smaller than a megabyte.
fn size(bytes: u64) -> String {
    if bytes < 1_000_000 {
        format!("{} KB", bytes.div_ceil(1000))
    } else {
        Bytes(bytes).to_string()
    }
}

fn described(contents: &Contents) -> String {
    let count = |number: u64, one: &str, more: &str| match number {
        1 => format!("1 {one}"),
        number => format!("{number} {more}"),
    };
    let mut text = format!(
        "  made {} by orcargo {}, of {}\n  {}, {}\n",
        utc(contents.made),
        contents.program,
        contents.folder,
        count(contents.people.into(), "account", "accounts"),
        count(contents.apps as u64, "app", "apps"),
    );
    if contents.needs_secret {
        text.push_str(
            "  Its stored secrets also need the passphrase in ORCARGO_SECRET, which is not in it.\n",
        );
    }
    for folder in &contents.elsewhere {
        text.push_str("  only in the list, nothing of it is here: ");
        text.push_str(folder);
        text.push('\n');
    }
    text
}

/// The passphrase in the first line of a file that nobody else can read.
fn from_file(path: &Path) -> anyhow::Result<Secret> {
    let named = || format!("cannot read the passphrase in {}", path.display());
    let metadata = std::fs::metadata(path).with_context(named)?;
    if metadata.mode() & 0o077 != 0 {
        bail!(
            "other accounts can read the passphrase; make the file yours alone: chmod 600 {}",
            path.display()
        );
    }
    let text = Secret::from(std::fs::read(path).with_context(named)?);
    let line = text.expose().split(|byte| *byte == b'\n').next();
    let line = line.unwrap_or_default();
    Ok(Secret::from(
        line.strip_suffix(b"\r").unwrap_or(line).to_vec(),
    ))
}

/// A new passphrase, typed twice.
fn chosen() -> anyhow::Result<Secret> {
    let first = asked(&format!(
        "Passphrase, at least {} characters: ",
        panel_backup::SHORTEST
    ))?;
    if asked("Again: ")?.expose() != first.expose() {
        bail!("the two are not the same; nothing was written");
    }
    Ok(first)
}

/// The keyboard without showing what is typed, until this is dropped.
struct Quiet(Termios);

impl Quiet {
    fn new() -> anyhow::Result<Self> {
        let before = tcgetattr(std::io::stdin()).context("cannot use the terminal")?;
        let mut quiet = before.clone();
        // Ctrl-C comes as a character too, so the terminal is never left without its echo.
        quiet.local_modes &= !(LocalModes::ECHO | LocalModes::ICANON | LocalModes::ISIG);
        tcsetattr(std::io::stdin(), OptionalActions::Flush, &quiet)
            .context("cannot use the terminal")?;
        Ok(Self(before))
    }
}

impl Drop for Quiet {
    fn drop(&mut self) {
        if tcsetattr(std::io::stdin(), OptionalActions::Flush, &self.0).is_err() {
            eprintln!("The terminal may not show what you type now; `stty sane` mends it.");
        }
    }
}

fn asked(question: &str) -> anyhow::Result<Secret> {
    let mut input = std::io::stdin();
    if !input.is_terminal() {
        bail!("nobody can type a passphrase here; give it with --passphrase-file");
    }
    eprint!("{question}");
    std::io::stderr().flush()?;
    // Room for every sensible one, so that no part of it stays behind in memory when it grows.
    let mut typed = Vec::with_capacity(1024);
    let ended = {
        let _quiet = Quiet::new()?;
        let mut byte = [0];
        loop {
            if input.read(&mut byte)? == 0 {
                break false;
            }
            match byte {
                [b'\n' | b'\r'] => break true,
                [3 | 4] => break false,
                // Backspace takes one character, which can be several bytes.
                [8 | 127] => while typed.pop().is_some_and(|last| last & 0xc0 == 0x80) {},
                // Ctrl-U takes the line.
                [21] => typed.clear(),
                [other] => typed.push(other),
            }
        }
    };
    eprintln!();
    let typed = Secret::from(typed);
    if !ended {
        bail!("no passphrase was given; nothing was done");
    }
    Ok(typed)
}
