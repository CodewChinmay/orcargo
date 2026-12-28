//! `orcargo deploy`: from a laptop, send the files of a version to the server and let the Orcargo
//! there do the work. The work does not depend on the connection: it goes on when that breaks.

use std::path::Path;
use std::time::Duration;

use thiserror::Error;

use crate::check;
use crate::config::Stack;
use crate::machine::{Machine, Output, RunError};
use crate::probe;
use crate::report::Outcome;
use crate::settings::Settings;
use crate::update::Person;
use crate::version::Version;

/// The last line of the log on the server, followed by the exit code.
const END: &str = "orcargo-exit ";
/// What the first look at the server prints when it could look.
const SEEN: &str = "orcargo-seen ";
/// What the server prints before streaming any deployment output.
const FOLLOW: &str = "orcargo-follow ";

/// Why a deploy stopped.
#[derive(Debug, Error)]
pub enum DeployError {
    /// The settings file does not say where the server is.
    #[error("no `server` is set for this environment")]
    NotSet,
    /// Nobody said which machine.
    #[error("say which server: `address` under `server` in the settings file, or --server")]
    NoAddress,
    /// The address could be read as an option or as two words.
    #[error("`{0}` is not an address for ssh; write user@host, or a name from ~/.ssh/config")]
    Address(String),
    /// The version has no tag, so there are no files to send.
    #[error("there is no git tag `{0}` here, so its files are not known; run `git fetch --tags`")]
    NoTag(String),
    /// The settings on this laptop are not ready to be sent.
    #[error("the settings for the server are not ready: {0}")]
    Settings(String),
    /// The server could not be used.
    #[error("{0}")]
    Server(String),
    /// A program did not run.
    #[error(transparent)]
    Run(#[from] RunError),
    /// The person said no.
    #[error("nothing was changed")]
    Refused,
    /// The server has no deploy record for this environment.
    #[error("no deployment has started for `{environment}` in {folder}. Start it with `orcargo deploy <version> --first`")]
    NoDeployment {
        /// The selected environment.
        environment: String,
        /// Its deployment folder on the server.
        folder: String,
    },
    /// SSH or the remote log could not be opened.
    #[error("could not open the deployment log in {0} over SSH")]
    CannotFollow(String),
    /// The log stopped before reporting a result.
    #[error(
        "the deployment log ended before Orcargo saw the result. Check again with `orcargo deploy --follow`"
    )]
    Lost,
    /// The server says it failed, and has shown why.
    #[error("the server did not finish it; the reason is above. Commands named there run on the server, in {0}")]
    Failed(String),
}

enum Follow {
    Connecting,
    NotDeployed,
    Reading,
    Finished(bool),
}

/// What to do.
#[derive(Debug)]
pub struct Plan<'a> {
    /// The version to bring to the server.
    pub version: &'a Version,
    /// Whether this is the first start of a new server.
    pub first: bool,
    /// The program to send, built for the server.
    pub program: Option<&'a Path>,
}

/// A place on another machine, reached with `ssh`.
pub struct Server<'a> {
    stack: &'a Stack,
    machine: &'a dyn Machine,
    address: String,
    folder: &'a str,
    tag_prefix: &'a str,
    panel: bool,
}

/// A word for a shell, whatever is in it.
pub(crate) fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

pub(crate) fn message_of_server(said: &str) -> String {
    if said.trim().is_empty() {
        "the server did not return an Orcargo status report".to_owned()
    } else {
        probe::message_of(&Settings::default(), said)
    }
}

impl<'a> Server<'a> {
    /// Finds the server of an environment. `address` wins over the settings file.
    ///
    /// # Errors
    /// When it is not known where the server is.
    pub fn new(
        stack: &'a Stack,
        machine: &'a dyn Machine,
        address: Option<&str>,
    ) -> Result<Self, DeployError> {
        let config = stack.settings.server.as_ref().ok_or(DeployError::NotSet)?;
        let address = address
            .or(config.address.as_deref())
            .ok_or(DeployError::NoAddress)?;
        let bad = |c: char| c.is_whitespace() || c.is_control();
        if address.is_empty() || address.starts_with('-') || address.contains(bad) {
            return Err(DeployError::Address(address.to_owned()));
        }
        Ok(Self {
            stack,
            machine,
            address: address.to_owned(),
            folder: &config.folder,
            tag_prefix: &config.tag_prefix,
            panel: false,
        })
    }

    /// A workspace panel uses a configured server and only noninteractive, verified SSH.
    /// # Errors
    /// When there is no usable configured target.
    pub(crate) fn for_panel(
        stack: &'a Stack,
        machine: &'a dyn Machine,
    ) -> Result<Self, DeployError> {
        Ok(Self {
            panel: true,
            ..Self::new(stack, machine, None)?
        })
    }

    /// The line that runs a script on the server, in the folder of the stack.
    fn remote(&self, script: &str) -> String {
        let script = format!("cd {} || exit 1\n{script}", quoted(self.folder));
        self.anywhere(&script)
    }

    fn anywhere(&self, script: &str) -> String {
        // Two shells read it: the login shell of the server, and the `sh` it starts.
        let command = format!("exec sh -c {}", quoted(script));
        let panel = if self.panel {
            " -o BatchMode=yes -o StrictHostKeyChecking=yes -o ForwardAgent=no -o ForwardX11=no -o ClearAllForwardings=yes -o ControlMaster=no -o ControlPath=none"
        } else {
            ""
        };
        format!(
            "ssh -o ConnectTimeout=15 -o ServerAliveInterval=15 -o ServerAliveCountMax=4{panel} -- {} {}",
            quoted(&self.address),
            quoted(&command)
        )
    }

    /// Runs a line and keeps what it says.
    fn quiet(&self, line: &str) -> Result<(bool, Vec<String>), DeployError> {
        let mut lines = Vec::new();
        let good = self.machine.step(line, &[], &mut |text| {
            lines.push(probe::clean(&Settings::default(), text));
        })?;
        Ok((good, lines))
    }

    /// Runs a line that must succeed.
    fn must(&self, line: &str, what: &str) -> Result<Vec<String>, DeployError> {
        let (good, lines) = self.quiet(line)?;
        if good {
            return Ok(lines);
        }
        let said = probe::message_of(&Settings::default(), &lines.join("\n"));
        Err(DeployError::Server(format!("{what} failed: {said}")))
    }

    fn state(&self) -> String {
        quoted(&format!(".orcargo/{}", self.stack.environment))
    }

    /// What the Orcargo on the server answers as JSON to a command that only looks; nothing when no
    /// settings file is there yet. The shell lines `before` and `after` run around it.
    pub(crate) fn ask(
        &self,
        before: &str,
        command: &str,
        after: &str,
    ) -> Result<Option<Output>, DeployError> {
        let folder = quoted(self.folder);
        let environment = quoted(&self.stack.environment);
        let script = format!(
            "[ -d {folder} ] || {{ echo '{SEEN}nothing'; exit 0; }}\n\
             cd {folder} || exit 1\n\
             [ -f orcargo.yaml ] || {{ echo '{SEEN}nothing'; exit 0; }}\n\
             program=./.orcargo/orcargo\n\
             [ -x \"$program\" ] || program=$(command -v orcargo) || {{ echo 'install Orcargo on the server to read reports' >&2; exit 1; }}\n\
             {before}\n\
             \"$program\" {command} --env {environment} --json\n\
             {after}"
        );
        let answer = self.machine.run(
            "sh",
            &["-c", &self.anywhere(&script)],
            Duration::from_secs(75),
        )?;
        let nothing = answer.stdout.trim() == format!("{SEEN}nothing");
        Ok((!nothing).then_some(answer))
    }

    /// Reads the status or the preflight report of the configured remote stack.
    pub(crate) fn report(&self, check: bool) -> Result<Option<crate::report::Report>, DeployError> {
        let command = if check { "check" } else { "status" };
        let Some(answer) = self.ask("", command, "")? else {
            return Ok(None);
        };
        let report: crate::report::Report = serde_json::from_str(&answer.stdout).map_err(|_| {
            let said = if answer.stderr.trim().is_empty() {
                "the server did not return an Orcargo JSON report"
            } else {
                &answer.stderr
            };
            DeployError::Server(message_of_server(said))
        })?;
        if report.format != 1
            || report.command != command
            || report.environment != self.stack.environment
            || report.name != self.stack.name
        {
            return Err(DeployError::Server(
                "the remote report does not match this environment".to_owned(),
            ));
        }
        Ok(Some(report))
    }

    /// Brings a version to the server and waits until it runs there.
    ///
    /// # Errors
    /// What stopped it. Before the question nothing on the server was changed.
    pub fn deploy(&self, plan: &Plan<'_>, person: &mut dyn Person) -> Result<(), DeployError> {
        let tag = format!("{}{}", self.tag_prefix, plan.version);
        let known = format!(
            "git rev-parse --quiet --verify {}",
            quoted(&format!("refs/tags/{tag}^{{commit}}"))
        );
        let (found, lines) = self.quiet(&known)?;
        if !found {
            return Err(DeployError::NoTag(tag));
        }
        let revision = lines
            .first()
            .map(String::as_str)
            .filter(|id| {
                matches!(id.len(), 40 | 64) && id.bytes().all(|byte| byte.is_ascii_hexdigit())
            })
            .ok_or_else(|| {
                DeployError::Server("git did not return the release commit".to_owned())
            })?;
        let send_settings = self.look(person)?;
        let (action, what) = if plan.first {
            ("install", "for the first time")
        } else {
            ("update", "over the version that runs there")
        };
        person.show(&format!(
            "\n{}, {}: version {} on {}, {what}.",
            self.stack.name, self.stack.environment, plan.version, self.address
        ));
        person.show(&format!(
            "The files of {tag} ({revision}) go to {}. Files on the server that git does not know stay.",
            self.folder
        ));
        if let Some(path) = &send_settings {
            person.show(&format!(
                "The server has no {path} yet; the one on this laptop is sent, readable for its owner only."
            ));
        }
        if !person.agrees("The stack may stop. Go on?") {
            return Err(DeployError::Refused);
        }

        self.send(plan, &tag, revision, send_settings.as_deref(), person)?;
        self.start(action, plan.version)?;
        self.follow(person)
    }

    /// Looks at the server without changing it. The answer is the env file that must be sent.
    fn look(&self, person: &mut dyn Person) -> Result<Option<String>, DeployError> {
        let env_file = self.stack.settings.env_file.as_deref();
        let env_path = env_file.map(|path| path.to_string_lossy().into_owned());
        // Absent folders are fine: it can be a new server.
        let script = format!(
            "docker compose version >/dev/null || exit 1\n\
             docker info >/dev/null || exit 1\n\
             cd {} 2>/dev/null && [ -e {} ] && echo '{SEEN}settings' || echo '{SEEN}nothing'",
            quoted(self.folder),
            quoted(env_path.as_deref().unwrap_or("."))
        );
        person.show(&format!("Looking at {}.", self.address));
        let lines = self.must(&self.anywhere(&script), "looking at the server")?;
        let there = lines
            .iter()
            .any(|line| line.trim() == format!("{SEEN}settings"));
        let (false, Some(path)) = (there, env_path) else {
            return Ok(None);
        };
        if self.panel {
            return Err(DeployError::Settings(format!(
                "prepare {path} on the server before deploying from the workspace panel"
            )));
        }
        // What is sent is never replaced later, so it must be good now.
        let settings = probe::settings(self.stack, self.machine).map_err(|error| {
            DeployError::Settings(format!(
                "the server has no {path}, and here: {error}. Fill it in on one of the two"
            ))
        })?;
        let wrong: Vec<String> = check::compare(self.stack, self.machine, &settings)
            .into_iter()
            .filter(|finding| finding.outcome == Outcome::Fail)
            .map(|finding| finding.detail.into_string())
            .collect();
        if wrong.is_empty() {
            Ok(Some(path))
        } else {
            Err(DeployError::Settings(wrong.join("; ")))
        }
    }

    fn send(
        &self,
        plan: &Plan<'_>,
        tag: &str,
        revision: &str,
        env_file: Option<&str>,
        person: &mut dyn Person,
    ) -> Result<(), DeployError> {
        // In a folder of a repository, `git archive` takes that folder only. Files that git does not
        // know, such as the env file, are never in it.
        person.show(&format!("\nSending the files of {tag}."));
        let folder = quoted(self.folder);
        let unpack = self.anywhere(&format!(
            "[ ! -s {folder}/.orcargo/{0}/deploy.pid ] || ! kill -0 \"$(cat {folder}/.orcargo/{0}/deploy.pid)\" 2>/dev/null \
             || {{ echo 'an earlier deploy still runs there; look with: orcargo deploy --follow' >&2; exit 1; }}\n\
             mkdir -p {folder} && tar -x -C {folder} -f -",
            quoted(&self.stack.environment)
        ));
        let archive = format!("git archive --format=tar {}", quoted(revision));
        self.must(&format!("{archive} | {unpack}"), "sending the files")?;
        if let Some(path) = env_file {
            person.show(&format!("Sending {path}."));
            // `set -C`: a file that appeared in the meantime is not replaced.
            let write = self.remote(&format!("umask 077; set -C; cat > {}", quoted(path)));
            let local = self.stack.path(Path::new(path));
            let line = format!("{write} < {}", quoted(&local.to_string_lossy()));
            self.must(&line, "sending the settings")?;
        }
        if let Some(program) = plan.program {
            person.show("Sending orcargo.");
            let write = self.remote(
                "mkdir -p .orcargo && cat > .orcargo/orcargo.new && chmod 755 .orcargo/orcargo.new \
                 && mv .orcargo/orcargo.new .orcargo/orcargo",
            );
            let program = std::path::absolute(program)
                .map_err(|error| DeployError::Server(format!("cannot use the program: {error}")))?;
            let line = format!("{write} < {}", quoted(&program.to_string_lossy()));
            self.must(&line, "sending orcargo")?;
        }
        Ok(())
    }

    /// Starts the work on the server, apart from this connection.
    fn start(&self, action: &str, version: &Version) -> Result<(), DeployError> {
        let state = self.state();
        let environment = quoted(&self.stack.environment);
        let work = format!(
            "ORCARGO_DETACHED=1 \"$0\" {action} {version} --env {environment} --yes; echo \"{END}$?\""
        );
        let script = format!(
            "program=./.orcargo/orcargo\n\
             [ -x \"$program\" ] || program=$(command -v orcargo) \
             || {{ echo 'orcargo is not on the server; send it with --program <file>' >&2; exit 1; }}\n\
             \"$program\" --version >/dev/null || exit 1\n\
             mkdir -p {state} && : > {state}/deploy.log && chmod 600 {state}/deploy.log || exit 1\n\
             setsid sh -c {} \"$program\" > {state}/deploy.log 2>&1 < /dev/null &\n\
             echo $! > {state}/deploy.pid",
            quoted(&work)
        );
        self.must(&self.remote(&script), "starting on the server")
            .map(drop)
    }

    /// Shows what the server writes until it has finished.
    ///
    /// # Errors
    /// When the deployment has not started, the log cannot be followed, or the deployment failed.
    pub fn follow(&self, person: &mut dyn Person) -> Result<(), DeployError> {
        let state = self.state();
        let folder = quoted(self.folder);
        let script = format!(
            "[ -d {folder} ] || {{ echo '{FOLLOW}missing'; exit 0; }}\n\
             cd {folder} || exit 1\n\
             [ -s {state}/deploy.pid ] || {{ echo '{FOLLOW}missing'; exit 0; }}\n\
             [ -r {state}/deploy.log ] || exit 1\n\
             pid=$(cat {state}/deploy.pid) || exit 1\n\
             echo '{FOLLOW}ready'\n\
             tail -n +1 -f {state}/deploy.log & tail=$!\n\
             trap 'kill $tail 2>/dev/null' EXIT; trap 'exit 1' HUP TERM PIPE\n\
             while kill -0 \"$pid\" 2>/dev/null && kill -0 $tail 2>/dev/null; do sleep 1; done\n\
             sleep 1"
        );
        let mut status = Follow::Connecting;
        self.machine
            .step(&self.anywhere(&script), &[], &mut |text| {
                let text = probe::clean(&Settings::default(), text);
                match (&status, text.strip_prefix(FOLLOW), text.strip_prefix(END)) {
                    (Follow::Connecting, Some("missing"), _) => status = Follow::NotDeployed,
                    (Follow::Connecting, Some("ready"), _) => status = Follow::Reading,
                    (Follow::Reading, _, Some(end)) => status = Follow::Finished(end.trim() == "0"),
                    _ => person.show(&text),
                }
            })?;
        match status {
            Follow::Connecting => Err(DeployError::CannotFollow(self.folder.to_owned())),
            Follow::NotDeployed => Err(DeployError::NoDeployment {
                environment: self.stack.environment.clone(),
                folder: self.folder.to_owned(),
            }),
            Follow::Reading => Err(DeployError::Lost),
            Follow::Finished(true) => Ok(()),
            Follow::Finished(false) => Err(DeployError::Failed(self.folder.to_owned())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::quoted;

    #[test]
    fn a_word_stays_one_word() {
        for text in ["a b", "it's", "$(x)", "';rm -rf /;'", "\"\\\n"] {
            let output = std::process::Command::new("sh")
                .args(["-c", &format!("printf %s {}", quoted(text))])
                .output()
                .unwrap();
            assert_eq!(String::from_utf8(output.stdout).unwrap(), text);
        }
    }
}
