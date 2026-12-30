//! The command line of `orcargo panel`: a backup of the panel itself, and putting one back.

use std::io::{IsTerminal as _, Read as _, Write as _};
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{bail, Context as _};
use clap::Subcommand;
use orcargo::asker::Asker;
use orcargo::machine::Machine as _;
use orcargo::panel_backup::{self, Contents};
use orcargo::panel_copies;
use orcargo::secret::Secret;
use orcargo::store::{self, Store};
use orcargo::time::utc;
use orcargo::units::Bytes;
use rustix::termios::{tcgetattr, tcsetattr, LocalModes, OptionalActions, Termios};

use super::{print, this_machine};
use crate::copies_command::{failed, listed, prepared, private, told};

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
    /// S3 storage of the panel: a backup of the panel every day, and the backups of its catalogue apps
    Copies {
        #[command(subcommand)]
        action: Copies,
    },
}

#[derive(Subcommand)]
pub(crate) enum Copies {
    /// Try the storage and keep it. From then on `serve` sends a backup of the panel every day, and the good
    /// backups of the catalogue apps that have no storage of their own
    Init {
        /// The file with the storage and its keys
        #[arg(long, value_name = "FILE")]
        env_file: PathBuf,
    },
    /// Make a backup of the panel now and send it
    Send,
    /// Which backups of the panel are in the storage. Changes nothing
    List {
        /// The file with the storage and its keys, where no panel is
        #[arg(long, value_name = "FILE")]
        env_file: Option<PathBuf>,
    },
    /// Bring a backup of the panel into a folder, for `orcargo panel restore`
    Fetch {
        /// The folder for it, which must be there
        folder: PathBuf,
        /// The name of the copy, as `orcargo panel copies list` shows it; otherwise the newest
        copy: Option<String>,
        /// The file with the storage and its keys, where no panel is
        #[arg(long, value_name = "FILE")]
        env_file: Option<PathBuf>,
    },
    /// Send no more copies and remove the file with the storage here. The copies stay in the storage
    Stop,
}

pub(crate) fn run(action: Action) -> anyhow::Result<ExitCode> {
    let data = store::data_folder_here()?;
    match action {
        Action::Copies { action } => return copies(action, &data),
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
                None => asked("Passphrase: ", PASSPHRASE)?,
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

fn copies(action: Copies, data: &Path) -> anyhow::Result<ExitCode> {
    let own = panel_copies::own(data);
    let machine = this_machine();
    let here = || match Store::existing(data)? {
        Some(_) => Ok(()),
        None => Err(anyhow::Error::from(panel_backup::Error::NoPanel(
            data.to_owned(),
        ))),
    };
    let given = |file: Option<PathBuf>| -> anyhow::Result<Option<PathBuf>> {
        let file = file.map(std::path::absolute).transpose()?;
        file.as_deref().map(private).transpose()?;
        Ok(file)
    };
    match action {
        Copies::Init { env_file } => {
            here()?;
            let file = std::path::absolute(env_file)?;
            private(&file)?;
            let new = panel_copies::init(&own, &machine, &file)?;
            print(&prepared(
                new,
                "`orcargo serve` sends the first backup of the panel within a minute.",
            ))?;
        }
        Copies::Send => {
            here()?;
            match panel_copies::send(&own, &machine, Asker::at_terminal(&machine)) {
                Ok(sent) => print(&told(&sent))?,
                Err(panel_copies::Error::Copy(error)) => return failed(error),
                Err(error) => return Err(error.into()),
            }
        }
        Copies::List { env_file } => {
            let found = panel_copies::list(&own, &machine, given(env_file)?.as_deref())?;
            if found.is_empty() {
                print("No backup of a panel is in the storage yet.\n")?;
            }
            print(&listed(&found))?;
        }
        Copies::Fetch {
            folder,
            copy,
            env_file,
        } => {
            let file = given(env_file)?;
            let folder = std::path::absolute(folder)?;
            let (mut broken, copy) = (None, copy.as_deref());
            let show = &mut |line: &str| {
                if let Err(error) = print(&format!("  {line}\n")) {
                    broken.get_or_insert(error);
                }
            };
            match panel_copies::fetch(&own, &machine, file.as_deref(), &folder, copy, show) {
                Ok(_) => print(
                    "The backup of the panel is there. Look at it with `orcargo panel restore <file> --check`; its passphrase \
                     is RESTIC_PASSWORD.\n",
                )?,
                Err(error) => return failed(error),
            }
            if let Some(error) = broken {
                return Err(error);
            }
        }
        Copies::Stop => {
            here()?;
            print(if panel_copies::stop(&own, &machine)? {
                "No more copies are sent. Those in the storage stay there.\n"
            } else {
                "This panel had no storage for copies.\n"
            })?;
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// A length for a person; most of these files are smaller than a megabyte.
pub(crate) fn size(bytes: u64) -> String {
    Bytes(bytes).with_kilobytes()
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
    let question = format!(
        "Passphrase, at least {} characters: ",
        panel_backup::SHORTEST
    );
    let first = asked(&question, PASSPHRASE)?;
    if asked("Again: ", PASSPHRASE)?.expose() != first.expose() {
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

/// What is typed here, and what to do when nobody can.
const PASSPHRASE: (&str, &str) = ("passphrase", "give it with --passphrase-file");

/// Asks for a secret that does not show while it is typed.
pub(crate) fn asked(question: &str, (what, otherwise): (&str, &str)) -> anyhow::Result<Secret> {
    let mut input = std::io::stdin();
    if !input.is_terminal() {
        bail!("nobody can type a {what} here; {otherwise}");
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
        bail!("no {what} was given; nothing was done");
    }
    Ok(typed)
}
