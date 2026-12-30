//! `orcargo create` and `orcargo build`: an app from the code in a folder, and a further version of it.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::Context as _;
use clap::Args;
use orcargo::apps::Name;
use orcargo::machine::{Local, Machine as _};
use orcargo::people::Moment;
use orcargo::stacks::{self, ListError, Listed};
use orcargo::store::{self, Store};
use orcargo::units::Bytes;
use orcargo::update::Person as _;
use orcargo::version::Version;
use orcargo::{build, job, lock, source, update};

use crate::{changed, Terminal};

#[derive(Args)]
struct Code {
    /// The folder with the code and its Dockerfile
    #[arg(default_value = ".")]
    folder: PathBuf,
    /// The most memory the build may use, such as 2GB; half of the machine when it is not given
    #[arg(long, value_name = "SIZE")]
    memory: Option<Bytes>,
}

#[derive(Args)]
pub(crate) struct Create {
    /// The name of the new app
    name: String,
    #[command(flatten)]
    code: Code,
}

#[derive(Args)]
pub(crate) struct Build {
    /// The app, by its name or its number in `orcargo stacks`
    app: String,
    #[command(flatten)]
    code: Code,
}

impl Create {
    pub(crate) fn run(self) -> anyhow::Result<ExitCode> {
        let name = Name::parse(self.name)?;
        source::check(&self.code.folder)?;
        let data = store::data_folder_here()?;
        let machine = Local::new(".".into());
        let version = version(&machine)?;
        let mut terminal = Terminal::new(true, &machine);
        let mut store = Store::create(&data)?;
        let by = terminal.asker();
        let now = Moment(machine.now());
        let app = build::make(
            &mut store,
            &machine,
            name,
            &version,
            by.as_ref(),
            now,
            |_| Ok(()),
        )?;
        drop(store);
        terminal.show(&format!(
            "App {} is number {} on the list, in {}.",
            app.name,
            app.number,
            app.folder.display()
        ));
        self.code.build(&data, &app, &version, &mut terminal)
    }
}

impl Build {
    pub(crate) fn run(&self) -> anyhow::Result<ExitCode> {
        source::check(&self.code.folder)?;
        let data = store::data_folder_here()?;
        let machine = Local::new(".".into());
        let store = Store::existing(&data)?.ok_or_else(|| ListError::Unknown(self.app.clone()))?;
        let app = stacks::find(&store, &self.app)?;
        drop(store);
        let mut terminal = Terminal::new(true, &machine);
        self.code
            .build(&data, &app, &version(&machine)?, &mut terminal)
    }
}

fn version(machine: &Local) -> anyhow::Result<Version> {
    build::version_at(machine.now()).context("the clock of this machine gives no usable time")
}

impl Code {
    /// Builds this version, and starts it when the app never ran.
    fn build(
        &self,
        data: &Path,
        app: &Listed,
        version: &Version,
        terminal: &mut Terminal,
    ) -> anyhow::Result<ExitCode> {
        let stack = app.stack.as_ref().with_context(|| {
            let why = app.state.sentence().unwrap_or("it cannot be read");
            format!("cannot use {}: {why}", app.name)
        })?;
        let machine = Local::new(stack.folder.clone());
        let built = job::build_in_terminal(stack, &machine, terminal, version, |person| {
            build::run(
                stack,
                &machine,
                data,
                build::Code::Folder(&self.folder),
                version,
                self.memory,
                person,
            )
        });
        let again = format!("Try again with: orcargo build {} <folder>", app.number);
        if let Err(error) = built {
            eprintln!("\norcargo: {error}");
            terminal.show(&again);
            return Ok(ExitCode::from(1));
        }
        if build::ran(stack, &machine)? {
            terminal.show(&format!(
                "\nVersion {version} is built. Start it with:\n  orcargo update {version} --file {}",
                app.folder.join(&app.file).display()
            ));
            return Ok(ExitCode::SUCCESS);
        }
        let _lock = lock::change(stack)
            .with_context(|| format!("version {version} is built, but it was not started"))?;
        let started = update::install(stack, &machine, terminal, version);
        let failed = started.is_err();
        let code = changed(started);
        if failed {
            terminal.show(&again);
        }
        code
    }
}
