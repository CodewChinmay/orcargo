//! Interactive setup of the panel owned by one workspace.

use std::io::{self, IsTerminal as _, Write as _};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use anyhow::{bail, Context as _};
use orcargo::accounts::Accounts;
use orcargo::asker::Asker;
use orcargo::machine::{Files as _, Local, Machine as _};
use orcargo::people::Moment;
use orcargo::store::{self, Store};
use orcargo::{config, init, lock, serve, stacks, trust};

use crate::{clock, first_owner_text, listen, print, serve_panel, show_in_browser};

const DATA: &str = ".orcargo/panel";

struct Workspace {
    root: PathBuf,
    folders: Vec<PathBuf>,
    git: bool,
}

impl Workspace {
    fn discover(here: &Path, machine: &Local) -> io::Result<Self> {
        if let Some(root) = here
            .ancestors()
            .find(|folder| machine.exists(&folder.join(".git")))
        {
            let folders = here
                .ancestors()
                .take_while(|folder| folder.starts_with(root))
                .flat_map(|folder| [folder.to_owned(), folder.join("deployment")])
                .collect();
            return Ok(Self {
                root: root.to_owned(),
                folders,
                git: true,
            });
        }
        let mut folders = Vec::new();
        for folder in here.ancestors() {
            folders.extend([folder.to_owned(), folder.join("deployment")]);
            if machine.exists(&folder.join(DATA)) {
                return Ok(Self {
                    root: folder.to_owned(),
                    folders,
                    git: false,
                });
            }
            for candidate in folders.iter().rev().take(2) {
                if machine.exists(&candidate.join(config::FILE_NAME))
                    || has_compose(candidate, machine)?
                {
                    let root = if folder.ends_with("deployment") {
                        folder.parent().unwrap_or(folder)
                    } else {
                        folder
                    };
                    return Ok(Self {
                        root: root.to_owned(),
                        folders,
                        git: false,
                    });
                }
            }
        }
        Ok(Self {
            root: here.to_owned(),
            folders,
            git: false,
        })
    }

    fn known_settings(&self, machine: &Local) -> Option<PathBuf> {
        self.folders
            .iter()
            .map(|folder| folder.join(config::FILE_NAME))
            .find(|file| machine.exists(file))
    }

    fn settings(&self, machine: &Local) -> anyhow::Result<Option<PathBuf>> {
        if let Some(file) = self.known_settings(machine) {
            return Ok(Some(file));
        }
        for folder in &self.folders {
            if has_compose(folder, machine)? {
                let file = folder.join(config::FILE_NAME);
                trust::kept(folder, keeper(), |path| machine.entry(path))?;
                print(&format!("Found Docker Compose in {}.\n", folder.display()))?;
                if matches!(
                    answer("Create orcargo.yaml and continue? [Y/n] ")?.as_deref(),
                    Some("" | "y" | "yes")
                ) {
                    let made = init::run(folder, &Local::new(folder.clone()))?;
                    print(&made.text())?;
                    return Ok(Some(file));
                }
                return Ok(None);
            }
        }
        print("Add a compose.yaml with an image and a service, then run orcargo again.\nSee https://github.com/faridlab/orcargo/blob/main/docs/guide/workspace.md\n")?;
        Ok(None)
    }

    fn check_git(&self, machine: &Local) -> anyhow::Result<()> {
        if self.git {
            let output = machine.run(
                "git",
                &["ls-files", "-z", "--", DATA],
                Duration::from_secs(5),
            )?;
            if !output.success {
                bail!("Git could not verify that the workspace panel files are local");
            }
            if !output.stdout.is_empty() {
                bail!("Git tracks files in {DATA}; move the panel data out of the index before opening this workspace");
            }
        }
        Ok(())
    }
}

fn prepare(data: &Path, machine: &Local) -> anyhow::Result<()> {
    Store::make_folder(data)?;
    let ignore = data.join(".gitignore");
    match machine.create_private(&ignore, "*\n") {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            reject_link(machine, &ignore)?;
            if machine.read(&ignore)?.trim() != "*" {
                bail!(
                    "put a single * in {} to keep the workspace panel private",
                    ignore.display()
                );
            }
        }
        Err(error) => return Err(error.into()),
    }
    Ok(())
}

fn keeper() -> trust::Keeper {
    trust::Keeper {
        user: rustix::process::geteuid().as_raw(),
        group: None,
    }
}

fn has_compose(folder: &Path, machine: &Local) -> io::Result<bool> {
    match machine.list(folder) {
        Ok(names) => Ok(init::has_compose(&names)),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            Ok(false)
        }
        Err(error) => Err(error),
    }
}

fn reject_link(machine: &Local, path: &Path) -> anyhow::Result<()> {
    match machine.entry(path) {
        Ok(entry) if matches!(entry.kind, trust::Kind::Link(_)) => {
            bail!(
                "workspace panel files must stay in the workspace; {} is a link",
                path.display()
            )
        }
        Ok(_) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

pub(super) fn run(configure: bool) -> anyhow::Result<ExitCode> {
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        bail!("workspace setup and the browser panel need a terminal; run orcargo --help for scriptable commands");
    }
    let here = std::env::current_dir().context("cannot find the workspace")?;
    let workspace = Workspace::discover(&here, &Local::new(here.clone()))?;
    let machine = Local::new(workspace.root.clone());
    let data = workspace.root.join(DATA);
    check_panel(&workspace, &machine, &data)?;
    if machine.exists(&data.join(store::DATABASE)) {
        prepare(&data, &machine)?;
    }
    let ready = Store::existing(&data)?
        .map(|store| store.stacks())
        .transpose()?
        .is_some_and(|list| !list.is_empty());
    if (configure || !ready) && !register(&workspace, &machine, &data)? {
        return Ok(ExitCode::SUCCESS);
    }
    if let Some(port) = lock::panel_port(&data)? {
        if port == 7410 {
            bail!("the workspace panel already uses port 7410; open its address separately");
        }
        let accounts = Accounts::open(&data, port, clock())?;
        show_entrance(&data, port, &accounts, false)?;
        return Ok(ExitCode::SUCCESS);
    }
    let (listener, port) = workspace_listener(&data, &machine)?;
    serve_panel(
        data,
        listener,
        port,
        serve::Port::Own,
        crate::PanelEntrance::Workspace(workspace.known_settings(&machine)),
    )
}

/// Find an existing workspace panel without registering any stack.
pub(super) fn recovery_folder(here: &Path) -> anyhow::Result<Option<PathBuf>> {
    let workspace = Workspace::discover(here, &Local::new(here.to_owned()))?;
    let data = workspace.root.join(DATA);
    let machine = Local::new(workspace.root.clone());
    match machine.entry(&data) {
        Ok(_) => check_panel(&workspace, &machine, &data)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    }
    Ok(Some(data))
}

/// The page of one deployment in the workspace panel that runs for this stack; nothing when none runs or
/// it cannot be told. It holds no sign-in token: who opens it signs in there.
pub(super) fn deployment_page(stack: &config::Stack, job: u64) -> Option<String> {
    let machine = Local::new(stack.folder.clone());
    let workspace = Workspace::discover(&stack.folder, &machine).ok()?;
    if workspace.known_settings(&machine)? != stack.file {
        return None;
    }
    let data = workspace.root.join(DATA);
    trust::kept(&data, keeper(), |path| machine.entry(path)).ok()?;
    let port = lock::panel_port(&data).ok()??;
    let environment = encoded(&stack.environment);
    Some(format!(
        "http://127.0.0.1:{port}/#/environments/{environment}/deploy/{job}"
    ))
}

/// A name as one part of an address.
fn encoded(name: &str) -> String {
    use std::fmt::Write as _;
    name.bytes().fold(String::new(), |mut text, byte| {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            text.push(char::from(byte));
        } else {
            // Writing to a String cannot fail.
            let _ = write!(text, "%{byte:02X}");
        }
        text
    })
}

fn check_panel(workspace: &Workspace, machine: &Local, data: &Path) -> anyhow::Result<()> {
    trust::kept(data, keeper(), |path| machine.entry(path))?;
    workspace.check_git(machine)?;
    for path in [
        workspace.root.join(".orcargo"),
        data.to_owned(),
        data.join(store::DATABASE),
        data.join("orcargo.db-wal"),
        data.join("orcargo.db-shm"),
        data.join("secret.key"),
        data.join("port"),
    ] {
        reject_link(machine, &path)?;
    }
    Ok(())
}

fn register(workspace: &Workspace, machine: &Local, data: &Path) -> anyhow::Result<bool> {
    let Some(file) = workspace.settings(machine)? else {
        return Ok(false);
    };
    trust::settings_file(&file)?;
    let config = config::parse(&machine.read(&file)?, &file)?;
    print(&format!(
        "Workspace {}\nPanel data in {}\n",
        workspace.root.display(),
        data.display()
    ))?;
    if config
        .environments()
        .all(|(_, settings)| settings.server.is_some())
    {
        prepare(data, machine)?;
        return Ok(true);
    }
    let Some(environment) = choose_environment(&config)? else {
        return Ok(false);
    };
    let stack = config::load(&file, Some(environment))?;
    prepare(data, machine)?;
    prepare_env(&stack, machine)?;
    check_compose(&stack)?;
    let mut store = Store::create(data)?;
    let by = Asker::at_terminal(machine);
    match stacks::add(
        &mut store,
        &file,
        Some(environment),
        by.as_ref(),
        Moment(machine.now()),
    ) {
        Ok(_) | Err(stacks::ListError::Already(_)) => {}
        Err(error) => return Err(error.into()),
    }
    print(&format!(
        "Opening the workspace panel for {} {}.\n",
        stack.name, stack.environment
    ))?;
    Ok(true)
}

fn check_compose(stack: &config::Stack) -> anyhow::Result<()> {
    let machine = Local::new(stack.folder.clone());
    let docker = machine.run(
        "docker",
        &["info", "--format", "{{.ServerVersion}}"],
        Duration::from_secs(5),
    );
    if !docker.is_ok_and(|answer| answer.success) {
        return print("Docker is unavailable. Start it before using the stack.\n");
    }
    match orcargo::compose::project(stack, &machine) {
        Ok(_) => print("Docker is reachable and Compose could read the stack.\n"),
        // Compose's error can include values from the environment.
        Err(_) => {
            print("Compose could not read the stack. Open its checks in the panel for details.\n")
        }
    }
}

fn choose_environment(config: &config::Config) -> anyhow::Result<Option<&str>> {
    let names = config
        .environments()
        .filter_map(|(name, settings)| settings.server.is_none().then_some(name))
        .collect::<Vec<_>>();
    if names.is_empty() {
        return Ok(None);
    }
    let default = if names.len() == 1 {
        Some(0)
    } else {
        names.iter().position(|name| *name == "dev")
    };
    print("Choose an environment to add to the local panel:\n")?;
    for (index, name) in names.iter().enumerate() {
        print(&format!("  {}. {name}\n", index + 1))?;
    }
    print("  0. Cancel\n")?;
    let prompt = default.map_or_else(
        || "Choose a number: ".to_owned(),
        |index| format!("Choose a number [{}]: ", index + 1),
    );
    loop {
        match answer(&prompt)?.as_deref() {
            None | Some("0") => return Ok(None),
            Some("") if default.is_some() => {
                return Ok(default.and_then(|index| names.get(index)).copied())
            }
            Some(text) => {
                if let Some(name) = text
                    .parse::<usize>()
                    .ok()
                    .and_then(|number| number.checked_sub(1))
                    .and_then(|index| names.get(index))
                {
                    return Ok(Some(name));
                }
                print("Choose one of the numbers above.\n")?;
            }
        }
    }
}

fn answer(question: &str) -> anyhow::Result<Option<String>> {
    print(question)?;
    io::stdout().flush()?;
    let mut line = String::new();
    let length = io::stdin().read_line(&mut line)?;
    Ok((length != 0).then(|| line.trim().to_ascii_lowercase()))
}

fn prepare_env(stack: &config::Stack, machine: &Local) -> anyhow::Result<()> {
    let Some(path) = &stack.settings.env_file else {
        return Ok(());
    };
    let target = stack.path(path);
    if machine.exists(&target) {
        return Ok(());
    }
    let mut example = target.as_os_str().to_owned();
    example.push(".example");
    let example = PathBuf::from(example);
    if target.parent() == Some(stack.folder.as_path()) && machine.exists(&example) {
        let prompt = format!(
            "{} is missing. Copy {} as a private template? [y/N] ",
            target.display(),
            example.display()
        );
        if matches!(answer(&prompt)?.as_deref(), Some("y" | "yes")) {
            trust::settings_file(&example)?;
            machine.create_private(&target, &machine.read(&example)?)?;
            print(&format!(
                "Fill in your settings in {} before starting the stack.\n",
                target.display()
            ))?;
            return Ok(());
        }
    }
    print(&format!(
        "Create {} with your settings before starting the stack. The panel will show its status.\n",
        target.display()
    ))?;
    Ok(())
}

/// Bind the workspace's saved port when available, or an unused loopback port.
pub(super) fn workspace_listener(
    data: &Path,
    machine: &Local,
) -> anyhow::Result<(TcpListener, u16)> {
    let path = data.join("port");
    let saved = match machine.read(&path) {
        Ok(text) => Some(
            text.trim()
                .parse::<u16>()
                .context("invalid workspace panel port")?,
        ),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error.into()),
    };
    if let Some(port) = saved.filter(|port| *port >= 1024 && *port != 7410) {
        match orcargo::http::listen(port) {
            Ok(listener) => return Ok((listener, port)),
            Err(error) if error.kind() == io::ErrorKind::AddrInUse => {}
            Err(error) => return Err(error.into()),
        }
    }
    let (listener, port) = listen(0)?;
    if saved.is_none() {
        match machine.create_private(&path, &format!("{port}\n")) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok((listener, port))
}

pub(super) fn entrance(data: &Path, port: u16, accounts: &Accounts) -> anyhow::Result<()> {
    show_entrance(data, port, accounts, true)
}

fn show_entrance(
    data: &Path,
    port: u16,
    accounts: &Accounts,
    starting: bool,
) -> anyhow::Result<()> {
    let url = format!("http://127.0.0.1:{port}");
    let by = Asker::at_terminal(&Local::new(PathBuf::from("/")));
    let owner = accounts.first_link(by.as_ref())?;
    let link = owner
        .as_ref()
        .map_or(url.as_str(), store::ShownLink::expose);
    print(&format!(
        "{url}, the panel for this workspace.\n{}",
        owner
            .as_ref()
            .map_or_else(String::new, |link| first_owner_text(link.expose()))
    ))?;
    let folder = data.to_owned();
    let link = link.to_owned();
    let open = move || {
        if show_in_browser(&folder, &link).is_err() {
            eprintln!("orcargo: could not open a browser; use the link above");
        }
    };
    if starting {
        if std::thread::Builder::new()
            .name("open browser".into())
            .spawn(open)
            .is_err()
        {
            eprintln!("orcargo: could not open a browser; use the link above");
        }
    } else {
        open();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_deployment_subfolder_uses_the_git_workspace_database() -> anyhow::Result<()> {
        let root = std::env::temp_dir().join(format!("orcargo-workspace-{}", std::process::id()));
        let deployment = root.join("deployment");
        std::fs::create_dir_all(&deployment)?;
        // A worktree uses a .git file instead of a directory.
        std::fs::write(root.join(".git"), "gitdir: somewhere\n")?;
        std::fs::write(deployment.join(config::FILE_NAME), "")?;
        let machine = Local::new(deployment.clone());
        let workspace = Workspace::discover(&deployment, &machine)?;
        assert_eq!(workspace.root, root);
        assert_eq!(
            workspace.settings(&machine)?,
            Some(deployment.join(config::FILE_NAME))
        );
        assert_eq!(recovery_folder(&deployment)?, None);
        std::fs::remove_dir_all(&root)?;
        Ok(())
    }
}
