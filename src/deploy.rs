//! `orcargo deploy`: from a laptop, send the files of a version to the server and let the Orcargo
//! there do the work. The work does not depend on the connection: it goes on when that breaks.

use std::path::Path;
use std::time::Duration;

use thiserror::Error;

use crate::check;
use crate::config::{self, Environment, Stack};
use crate::deploy_key::{self, Fingerprint, Request};
use crate::history::{self, DeploymentId};
use crate::lock;
use crate::logs::{self, Wanted};
use crate::machine::{Machine, Output, RunError};
use crate::probe;
use crate::progress::{Artifact, ReleaseRef, Stage};
use crate::release::look::{input, is_name, script, Look, Question, Rules};
use crate::release::source::Source;
use crate::release::{Review, Steps, Target};
use crate::report::{Finding, Outcome};
use crate::rules::{self, Reason, ReleaseRules, Verdict};
use crate::settings::Settings;
use crate::update::{Person, UNPROVEN};
use crate::version::{self, Version};

/// The last line of the log on the server, followed by the exit code.
const END: &str = "orcargo-exit ";
/// What the first look at the server prints when it could look.
const SEEN: &str = "orcargo-seen ";
/// What the server prints before streaming any deployment output.
const FOLLOW: &str = "orcargo-follow ";
/// How long reading a file from git may take.
const GIT_LIMIT: Duration = Duration::from_secs(15);
/// How long the look for a review may take: it asks registries about every image.
const REVIEW_LIMIT: Duration = Duration::from_mins(3);
/// Ends what is sent, so that a stream which broke off, or a program here that failed, is seen there.
const WHOLE: &str = "orcargo-whole";
const EARLIER: &str = "an earlier deploy still runs there; look with: orcargo deploy --follow";
/// The label of the finding whether the server can put a release into its place as a whole.
const WHOLE_RELEASE: &str = "whole release";
const TOO_OLD: &str = "the orcargo on the server is missing or too old to change all files at once; send a newer one with --program <file>";
/// The server gets no way back into this computer, and no connection of another program is used.
const CLOSED: &str = "-o ForwardAgent=no -o ForwardX11=no -o ClearAllForwardings=yes -o ControlMaster=no -o ControlPath=none";
const HELD: &str = "another change of this stack runs on the server now";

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
    /// The release or the server is not what the person agreed to.
    #[error("the release is no longer what was reviewed: {0}. Nothing was sent; review it again")]
    Changed(String),
    /// The review shows that this deployment cannot work.
    #[error("the review found what must be fixed first: {0}. Nothing was changed")]
    NotReady(String),
    /// Releases are held, or the environment does not take this version.
    #[error("{0}. Nothing was sent. In an emergency, let it through with --override \"<why>\"")]
    Held(String),
    /// Something works on the stack there.
    #[error("{0}. Nothing was sent")]
    Busy(&'static str),
    /// It stopped while the work was being started, so nobody here knows whether it began.
    #[error("{reason}. Sending changed nothing that is used in {folder}. The server calls this deployment {deployment}; when `orcargo deploy --follow` names it, the work was started there")]
    AfterSending {
        /// What went wrong.
        reason: Box<DeployError>,
        /// Its number there.
        deployment: String,
        /// The folder on the server.
        folder: String,
    },
    /// The review could not be written as JSON.
    #[error("cannot write the review: {0}")]
    Review(#[from] serde_json::Error),
    /// The system gave no random number for the name of the deployment.
    #[error("cannot name this deployment: {0}")]
    Random(getrandom::Error),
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
    /// The server said no to a key that may only change the version, or its work failed.
    #[error("this version was not reached. What runs there now: `orcargo deploy --follow --version-only`")]
    WithKey,
    /// The program there cannot put a release into its place as a whole.
    #[error("{TOO_OLD}. Nothing was sent")]
    TooOld,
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
    /// The id of the review that was agreed to. The deployment stops when the review has another now.
    pub approved: Option<&'a str>,
    /// Nobody reads along, so a review that shows a failure stops the deployment.
    pub unattended: bool,
    /// Why the release goes on even when the rules of the environment refuse it.
    pub despite: Option<&'a Reason>,
}

/// A release as git has it here.
struct Tagged {
    tag: String,
    revision: String,
}

/// The settings that go along with a release, and what was found while reading them.
struct Prepared {
    config: Option<config::Config>,
    finding: Finding,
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

/// Shell that defines `alive <folder> <number>`: whether the work of a deployment still runs. The number of a
/// process can belong to another program after a restart, so its command must name the deployment. Asking for
/// that needs no right to send it a signal.
pub(crate) const ALIVE: &str = r#"alive() {
  pid=$(cat "$1/pid" 2>/dev/null) && [ -n "$pid" ] || return 1
  if [ -r "/proc/$pid/cmdline" ]; then tr '\0' ' ' < "/proc/$pid/cmdline" | grep -q "$2"
  else ps -ww -p "$pid" -o args= 2>/dev/null | grep -q "$2"; fi
}
"#;

/// The finding about what will show that the new version works.
const PROOF: &str = "health proof";

/// Whether the server will be able to tell that the new version works, and not only runs.
fn proof_finding(
    settings: &Environment,
    source: Result<&Source, &'static str>,
    overridden: bool,
) -> Finding {
    let new = |outcome, detail: &str| Finding::new(PROOF, outcome, detail);
    let health = &settings.health;
    if health.url.is_some() || health.command.is_some() {
        return new(Outcome::Ok, "the application itself is asked");
    }
    let setting = settings.version_setting.as_deref().unwrap_or_default();
    let checked = source.map(|source| source.checks_the_version(setting));
    match (checked, health.required) {
        (Ok(Some(true)), _) => new(Outcome::Ok, "a service with the version has a check of its own"),
        (_, Some(false)) => new(
            Outcome::Warn,
            "it may only run and not work: `health.required` is false",
        ),
        (Ok(Some(false)), _) if !overridden => new(
            Outcome::Fail,
            &format!("nothing could show that the application works: {UNPROVEN}; or set `health.required: false`"),
        ),
        _ => new(
            Outcome::Unknown,
            "whether a service has a check of its own cannot be read here; the server looks before it begins",
        ),
    }
}

/// Whether the environment takes this version now, by the rules on the server and those of the release.
fn rules_finding(version: &Version, own: Option<&ReleaseRules>, look: &Look) -> Finding {
    let new = |outcome, detail: &str| Finding::new(rules::LABEL, outcome, detail);
    let mut refusals = rules::refusals(version, None, None, own);
    let answer = look.rules();
    if let Rules::Said(said) = &answer {
        for one in said {
            if !refusals.contains(one) {
                refusals.push(probe::clean(&Settings::default(), one).into());
            }
        }
    }
    if matches!(answer, Rules::Unreadable) {
        refusals.push("the server cannot read the rules in force there".into());
    }
    if !refusals.is_empty() {
        return new(Outcome::Fail, &rules::joined(&refusals));
    }
    match answer {
        Rules::Unknown => new(
            Outcome::Unknown,
            "no orcargo on the server could say which rules are in force; the one that is sent looks before it begins",
        ),
        Rules::Older if own.is_some() => new(
            Outcome::Warn,
            "the orcargo on the server is too old for `release` in the settings file; send a newer one with --program <file>",
        ),
        _ => new(
            Outcome::Ok,
            "releases are not held, and the environment takes this version",
        ),
    }
}

fn environment_of<'a>(config: &'a config::Config, name: &str) -> Option<&'a Environment> {
    config
        .environments()
        .find_map(|(known, settings)| (known == name).then_some(settings))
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
        self.ssh(&format!("exec sh -c {}", quoted(script)))
    }

    /// The line that gives the server a command.
    fn ssh(&self, command: &str) -> String {
        // Nobody can answer a question of `ssh` in the panel. In a terminal a person may type a password and
        // compare the key of a new server; without a terminal such a server is refused there too.
        let asks = if self.panel {
            "-o BatchMode=yes -o StrictHostKeyChecking=yes"
        } else {
            "-o StrictHostKeyChecking=ask"
        };
        format!(
            "ssh -o ConnectTimeout=15 -o ServerAliveInterval=15 -o ServerAliveCountMax=4 {asks} {CLOSED} -- {} {}",
            quoted(&self.address),
            quoted(command)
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

    /// The script that has the Orcargo on the server look, and write JSON.
    fn looking(&self, before: &str, command: &str, words: &str, after: &str) -> String {
        let folder = quoted(self.folder);
        let environment = quoted(&self.stack.environment);
        format!(
            "[ -d {folder} ] || {{ echo '{SEEN}nothing'; exit 0; }}\n\
             cd {folder} || exit 1\n\
             [ -f orcargo.yaml ] || {{ echo '{SEEN}nothing'; exit 0; }}\n\
             program=./.orcargo/orcargo\n\
             [ -x \"$program\" ] || program=$(command -v orcargo) || {{ echo 'install Orcargo on the server to read reports' >&2; exit 1; }}\n\
             {before}\n\
             \"$program\" {command} --env {environment} --json{words}\n\
             {after}"
        )
    }

    /// Shows the logs of the stack on the server, line by line. The Orcargo there reads them, as only it can
    /// hide the settings of the server.
    ///
    /// # Errors
    /// When the server cannot be reached, or has no log to show.
    pub fn logs(
        &self,
        wanted: &Wanted,
        follow: bool,
        tell: &mut dyn FnMut(logs::Event),
    ) -> Result<(), DeployError> {
        let mut words = vec!["logs".to_owned()];
        words.extend(follow.then(|| "--follow".to_owned()));
        words.extend(wanted.arguments().iter().map(|word| quoted(word)));
        let script = self.looking("", &words.join(" "), "", "");
        let mut said = Vec::new();
        let good = self
            .machine
            .step(&self.anywhere(&script), &[], &mut |text| {
                if let Ok(mut line) = serde_json::from_str::<logs::Line>(text) {
                    line.text = probe::clean(&Settings::default(), &line.text);
                    tell(logs::Event::Line(line));
                } else if !text.trim().is_empty() {
                    let text = probe::clean(&Settings::default(), text);
                    if follow && !text.starts_with(SEEN) {
                        tell(logs::Event::Trouble(text.clone()));
                    }
                    said.push(text);
                }
            })?;
        let nothing = format!("{SEEN}nothing");
        if said.iter().any(|line| line.trim() == nothing) {
            return Err(DeployError::Server(format!(
                "nothing is deployed in {} yet",
                self.folder
            )));
        }
        if good {
            // What was left out is told by the Orcargo there.
            if !follow {
                for line in said {
                    tell(logs::Event::Trouble(line));
                }
            }
            return Ok(());
        }
        if said
            .iter()
            .any(|line| line.contains("unrecognized subcommand"))
        {
            return Err(DeployError::Server(
                "the Orcargo on the server is older and cannot show logs; deploy once with --program <file> to bring a newer one".to_owned(),
            ));
        }
        Err(DeployError::Server(message_of_server(&said.join("\n"))))
    }

    /// What the Orcargo on the server answers as JSON to a command that only looks; nothing when no
    /// settings file is there yet. The shell lines `before` and `after` run around it.
    pub(crate) fn ask(
        &self,
        before: &str,
        command: &str,
        after: &str,
    ) -> Result<Option<Output>, DeployError> {
        self.ask_with(before, command, "", after)
    }

    /// The same, with words that stand after every option.
    fn ask_with(
        &self,
        before: &str,
        command: &str,
        words: &str,
        after: &str,
    ) -> Result<Option<Output>, DeployError> {
        let script = self.looking(before, command, words, after);
        let answer = self.machine.run(
            "sh",
            &["-c", &self.anywhere(&script)],
            Duration::from_secs(75),
        )?;
        let nothing = answer.stdout.trim() == format!("{SEEN}nothing");
        Ok((!nothing).then_some(answer))
    }

    /// Holds releases on the server, ends that, or only looks; the answer is how it is there afterwards.
    ///
    /// # Errors
    /// When the server cannot be reached, or its Orcargo cannot do it.
    pub fn hold(
        &self,
        reason: Option<&Reason>,
        end: bool,
        version: Option<&Version>,
    ) -> Result<Verdict, DeployError> {
        let mut command = "hold".to_owned();
        if end {
            command.push_str(" --end");
        }
        if let Some(version) = version {
            command = format!("{command} --for {version}");
        }
        // Last, after the options: it can begin with a dash.
        let after = reason.map(|reason| format!(" -- {}", quoted(&reason.to_string())));
        let answer = self
            .ask_with("", &command, after.as_deref().unwrap_or_default(), "")?
            .ok_or_else(|| {
                DeployError::Server(format!("nothing is deployed in {} yet", self.folder))
            })?;
        let verdict = serde_json::from_str::<Verdict>(&answer.stdout).ok();
        verdict
            .filter(|verdict| verdict.format == Verdict::FORMAT)
            .ok_or_else(|| {
                DeployError::Server(if answer.stderr.contains("unrecognized subcommand") {
                    "the Orcargo on the server is older and cannot hold releases; deploy once with --program <file> to bring a newer one".to_owned()
                } else {
                    message_of_server(&answer.stderr)
                })
            })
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

    /// The commit of the tag of a version.
    fn tagged(&self, version: &Version) -> Result<Tagged, DeployError> {
        let tag = format!("{}{version}", self.tag_prefix);
        let known = format!(
            "git rev-parse --quiet --verify {}",
            quoted(&format!("refs/tags/{tag}^{{commit}}"))
        );
        let (found, lines) = self.quiet(&known)?;
        if !found {
            return Err(DeployError::NoTag(tag));
        }
        let revision = lines
            .into_iter()
            .next()
            .filter(|id| {
                matches!(id.len(), 40 | 64) && id.bytes().all(|byte| byte.is_ascii_hexdigit())
            })
            .ok_or_else(|| {
                DeployError::Server("git did not return the release commit".to_owned())
            })?;
        Ok(Tagged { tag, revision })
    }

    /// A file of the release, from the folder of the stack; nothing when git does not have it.
    fn file_of(&self, revision: &str, path: &str) -> Result<Option<String>, DeployError> {
        let name = format!("{revision}:./{path}");
        let shown = self.machine.run("git", &["show", &name], GIT_LIMIT)?;
        Ok(shown.success.then_some(shown.stdout))
    }

    /// Reads the settings file of the release: it replaces the one on the server, so its steps run and not
    /// those of the working copy here.
    fn prepare(&self, revision: &str, first: bool) -> Result<Prepared, DeployError> {
        let name = self.stack.file.file_name().unwrap_or_default();
        let name = name.to_string_lossy();
        let new = |outcome, detail: String| Finding::new("settings file", outcome, detail);
        let unknown = |why: String| Prepared {
            config: None,
            finding: new(
                Outcome::Unknown,
                format!("{why}, so its steps and its backup are not known"),
            ),
        };
        let Some(text) = self.file_of(revision, &name)? else {
            return Ok(unknown(format!("the release has no {name}")));
        };
        let Ok(config) = config::parse(&text, &self.stack.file) else {
            return Ok(unknown(format!(
                "this Orcargo cannot read the {name} of the release"
            )));
        };
        let wrong = match environment_of(&config, &self.stack.environment) {
            None => Some(format!("has no environment {}", self.stack.environment)),
            Some(settings) => match settings.verify(&self.stack.environment) {
                Err(error) => Some(format!("cannot be used: {error}")),
                Ok(()) if first && settings.install.is_empty() => {
                    Some("has no `install` steps".to_owned())
                }
                Ok(()) if !first && settings.update.is_none() => {
                    Some("has no `update` steps".to_owned())
                }
                Ok(()) => None,
            },
        };
        let finding = match wrong {
            Some(wrong) => new(Outcome::Fail, format!("the {name} of the release {wrong}")),
            None => new(Outcome::Ok, format!("the {name} of the release")),
        };
        Ok(Prepared {
            config: Some(config),
            finding,
        })
    }

    /// The settings of the release, or those here when it brings none that can be read.
    fn settings_of<'b>(&'b self, config: Option<&'b config::Config>) -> &'b Environment {
        config
            .and_then(|config| environment_of(config, &self.stack.environment))
            .unwrap_or(&self.stack.settings)
    }

    /// Shows what a deployment would bring, without changing anything here or on the server.
    ///
    /// # Errors
    /// When there is no such release, or the server cannot be looked at.
    pub fn review(&self, version: &Version, first: bool) -> Result<Review, DeployError> {
        self.review_of(&self.tagged(version)?, version, first)
    }

    fn review_of(
        &self,
        release: &Tagged,
        version: &Version,
        first: bool,
    ) -> Result<Review, DeployError> {
        let Prepared { config, finding } = self.prepare(&release.revision, first)?;
        let settings = self.settings_of(config.as_ref());
        let known = config.is_some();
        let target = Target {
            environment: &self.stack.environment,
            address: &self.address,
            folder: self.folder,
            version,
            tag: &release.tag,
            revision: &release.revision,
            first,
            setting: settings.version_setting.as_deref(),
            bare: self.sends_bare_version(settings),
            steps: settings
                .update
                .as_ref()
                .filter(|_| known && !first)
                .map(|update| Steps {
                    before_migrate: update.before_migrate.len(),
                    migrate: update.migrate.len(),
                    after_migrate: update.after_migrate.len(),
                }),
            backup: known
                && settings
                    .backup
                    .as_ref()
                    .is_some_and(|backup| backup.command.is_some()),
        };
        let text = self.compose_of(&release.revision, settings)?;
        let source = text.as_deref().map(Source::parse);
        let read = match &source {
            None => Err("the Compose file is not among the files of the release"),
            Some(None) => Err("the Compose file of the release cannot be read here"),
            Some(Some(source)) => Ok(source),
        };
        let look = self.see(
            version,
            settings,
            target.bare,
            false,
            text.as_deref().unwrap_or_default(),
            &read.map(Source::images).unwrap_or_default(),
        )?;
        let findings = vec![
            finding,
            self.env_finding(settings, look.fact("env").is_some()),
            // Not a failure: a program that is sent along can do it, and a review does not know of that.
            match look.fact("whole") {
                Some(_) => Finding::new(WHOLE_RELEASE, Outcome::Ok, "the files change all at once"),
                None => Finding::new(WHOLE_RELEASE, Outcome::Warn, TOO_OLD),
            },
            rules_finding(version, settings.release.as_ref(), &look),
            proof_finding(settings, read, look.fact("override").is_some()),
            match (look.fact("deploy"), look.fact("lock")) {
                (Some(_), _) => Finding::new("other changes", Outcome::Fail, EARLIER),
                (None, Some("held")) => Finding::new("other changes", Outcome::Fail, HELD),
                (None, Some("free")) => Finding::new(
                    "other changes",
                    Outcome::Ok,
                    "nothing else changes the stack now",
                ),
                _ => Finding::new(
                    "other changes",
                    Outcome::Unknown,
                    "the server has no `flock`, so whether another change runs was not seen",
                ),
            },
        ];
        let now = self.machine.now();
        Ok(Review::new(&target, read, &look, findings, now)?)
    }

    /// Whether the env file on this laptop, which goes along when the server has none, holds the version
    /// alone and not the name of an image, which could be a secret.
    fn sends_bare_version(&self, settings: &Environment) -> bool {
        let (false, Some(name)) = (self.panel, settings.version_setting.as_deref()) else {
            return false;
        };
        probe::settings(self.stack, self.machine).is_ok_and(|settings| {
            version::current(&settings, name)
                .is_ok_and(|version| settings.get(name) == Some(version.to_string().as_str()))
        })
    }

    /// The Compose file of the release. Nothing when the files that are sent do not hold it.
    fn compose_of(
        &self,
        revision: &str,
        settings: &Environment,
    ) -> Result<Option<String>, DeployError> {
        match deploy_key::inside(settings).and_then(Path::to_str) {
            Some(path) => self.file_of(revision, path.trim_start_matches("./")),
            None => Ok(None),
        }
    }

    /// Asks the server everything at once, with a shell and Docker only.
    fn see(
        &self,
        version: &Version,
        settings: &Environment,
        bare: bool,
        running_only: bool,
        text: &str,
        images: &str,
    ) -> Result<Look, DeployError> {
        let compose_file = settings.compose_file.to_string_lossy();
        let env_file = settings
            .env_file
            .as_ref()
            .map(|path| path.to_string_lossy());
        let question = Question {
            folder: self.folder,
            environment: &self.stack.environment,
            compose_file: &compose_file,
            env_file: env_file.as_deref(),
            setting: settings
                .version_setting
                .as_deref()
                .filter(|name| is_name(name)),
            version,
            bare,
            running_only,
        };
        let answer = self.machine.feed(
            "sh",
            &["-c", &self.anywhere(&script(&question))],
            &input(&question, text, images),
            REVIEW_LIMIT,
        )?;
        let look = Look::parse(&answer.stdout);
        if answer.success && look.complete() {
            return Ok(look);
        }
        let said = probe::message_of(&Settings::default(), &answer.stderr);
        Err(DeployError::Server(format!(
            "looking at the server failed: {said}"
        )))
    }

    fn env_finding(&self, settings: &Environment, there: bool) -> Finding {
        let new = |outcome, detail: String| Finding::new("env file", outcome, detail);
        let Some(path) = &settings.env_file else {
            return new(Outcome::Ok, "the settings file names none".to_owned());
        };
        let path = path.to_string_lossy();
        if there {
            return new(Outcome::Ok, format!("the {path} on the server stays"));
        }
        match self.ready_to_send(&path) {
            Ok(()) => new(
                Outcome::Ok,
                format!("the server has no {path}; the one on this laptop is sent"),
            ),
            Err(error) => new(Outcome::Fail, error.to_string()),
        }
    }

    /// Keeps the review that a person looks at, so that a later one can say what changed. Only the last
    /// one of an environment is kept, on this side.
    ///
    /// # Errors
    /// When it cannot be written.
    pub fn keep(&self, review: &Review) -> std::io::Result<()> {
        let folder = history::folder(self.stack);
        let _lock = lock::hold(
            self.stack,
            &folder.join("review.lock"),
            "another review is written down now",
        )
        .map_err(std::io::Error::other)?;
        let path = folder.join("review.json");
        let text = serde_json::to_string(review)?;
        match self.machine.create_private(&path, &text) {
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                self.machine.replace(&path, &text)
            }
            result => result,
        }
    }

    /// The review with this id, when it is the last one that was kept here.
    pub(crate) fn kept(&self, id: &str) -> Option<Review> {
        let path = history::folder(self.stack).join("review.json");
        // One that cannot be read counts as gone: it only helps to say what changed.
        let review: Review = serde_json::from_str(&self.machine.read(&path).ok()?).ok()?;
        (review.id == id).then_some(review)
    }

    /// Whether this review may be deployed as this plan says.
    fn allowed(&self, plan: &Plan<'_>, review: &Review) -> Result<(), DeployError> {
        if let Some(approved) = plan.approved.filter(|approved| *approved != review.id) {
            return Err(DeployError::Changed(self.kept(approved).map_or_else(
                || "it has another id now, and what it was before is not kept here".to_owned(),
                |before| before.differences(review).join("; "),
            )));
        }
        for busy in [EARLIER, HELD] {
            if review.findings.iter().any(|finding| finding.detail == busy) {
                return Err(DeployError::Busy(busy));
            }
        }
        if let (Some(refused), None) = (review.refused(), plan.despite) {
            return Err(DeployError::Held(refused.to_owned()));
        }
        // A person may go on past another finding, but not past a deployment that nothing can prove.
        let proof = |finding: &&Finding| finding.label == PROOF && finding.outcome == Outcome::Fail;
        if let Some(unproven) = review.findings.iter().find(proof) {
            return Err(DeployError::NotReady(unproven.detail.to_string()));
        }
        match review.failure_beside(rules::LABEL) {
            Some(wrong) if plan.unattended || plan.approved.is_some() => {
                Err(DeployError::NotReady(wrong))
            }
            _ => Ok(()),
        }
    }

    /// Brings a version to the server and waits until it runs there. What it will do is reviewed before the
    /// question and once more after the answer.
    ///
    /// # Errors
    /// What stopped it. Until the files are sent nothing on the server was changed.
    pub fn deploy(&self, plan: &Plan<'_>, person: &mut dyn Person) -> Result<(), DeployError> {
        person.stage(Stage::Review);
        let release = self.tagged(plan.version)?;
        let Tagged { tag, revision } = &release;
        let send_settings = self.look(person)?;
        let review = self.review_of(&release, plan.version, plan.first)?;
        let (action, what) = if plan.first {
            ("install", "for the first time")
        } else {
            ("update", "over the version that runs there")
        };
        person.show(&format!(
            "\n{}, {}: version {} on {}, {what}.",
            self.stack.name, self.stack.environment, plan.version, self.address
        ));
        person.show(review.text().trim_end());
        self.allowed(plan, &review)?;
        // Given to the server only when it is needed: an older Orcargo there does not know the option.
        let despite = plan.despite.filter(|_| review.refused().is_some());
        match (despite, plan.despite) {
            (Some(reason), _) => person.show(&format!(
                "\nWARNING: the rules of this environment refuse this version, and it goes on. The reason for the history: {reason}"
            )),
            (None, Some(_)) => person
                .show("\nNothing speaks against this version, so the reason of --override is not used."),
            (None, None) => {}
        }
        let able =
            |finding: &Finding| finding.label == WHOLE_RELEASE && finding.outcome == Outcome::Ok;
        if plan.program.is_none() && !review.findings.iter().any(able) {
            return Err(DeployError::TooOld);
        }
        let deployment = DeploymentId::random().map_err(DeployError::Random)?;
        let deployment = deployment.as_str().to_owned();
        person.release(&ReleaseRef {
            version: plan.version.clone(),
            revision: revision.clone(),
            review: review.id.clone(),
            address: self.address.clone(),
            folder: self.folder.to_owned(),
            deployment: deployment.clone(),
        });
        person.show(&format!(
            "The files of {tag} ({revision}) go to {}. Files on the server that git does not know stay.",
            self.folder
        ));
        if let Some(path) = &send_settings {
            person.show(&format!(
                "The server has no {path} yet; the one on this laptop is sent, readable for its owner only."
            ));
        }
        person.stage(Stage::Approval);
        if !person.agrees("The stack may stop. Go on?") {
            return Err(DeployError::Refused);
        }
        // An answer can take long. The commit stays the reviewed one even when the tag moved.
        let now = self.review_of(&release, plan.version, plan.first)?;
        if now.id != review.id {
            return Err(DeployError::Changed(review.differences(&now).join("; ")));
        }

        person.stage(Stage::Send);
        self.send(
            plan,
            &release,
            &deployment,
            send_settings.as_deref(),
            person,
        )?;
        person.stage(Stage::Start);
        self.start(action, &review, &deployment, despite)
            .map_err(|error| DeployError::AfterSending {
                deployment: deployment.clone(),
                reason: Box::new(error),
                folder: self.folder.to_owned(),
            })?;
        person.stage(Stage::Server);
        self.follow_one(Some(&deployment), person)?;
        person.stage(Stage::Verify);
        self.verify(&release, &review, person);
        Ok(())
    }

    /// Compares what runs now with what was reviewed. The server fetched the images by their names, so a name
    /// that moved after the last comparison is found here. The deployment itself is over.
    fn verify(&self, release: &Tagged, review: &Review, person: &mut dyn Person) {
        let (seen, said) = self
            .running(release, review)
            .unwrap_or_else(|error| (Artifact::Unknown, vec![error.to_string()]));
        person.artifact(seen);
        person.show(match seen {
            Artifact::Matches => "\nThe images that run are the reviewed ones.",
            Artifact::Differs => {
                "\nWARNING: what runs is NOT what was reviewed. An image changed while it was deployed."
            }
            Artifact::Unknown => "\nWhether the images that run are the reviewed ones is not known.",
        });
        for line in said {
            person.show(&format!("  {line}"));
        }
    }

    fn running(
        &self,
        release: &Tagged,
        review: &Review,
    ) -> Result<(Artifact, Vec<String>), DeployError> {
        let config = self.prepare(&release.revision, review.first)?.config;
        let settings = self.settings_of(config.as_ref());
        let text = self.compose_of(&release.revision, settings)?;
        let text = text.unwrap_or_default();
        let look = self.see(&review.version, settings, false, true, &text, "")?;
        Ok(review.compare(look.running().as_ref(), &settings.finishes))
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
        self.ready_to_send(&path)?;
        Ok(Some(path))
    }

    /// Whether the env file on this laptop may go to a server that has none.
    fn ready_to_send(&self, path: &str) -> Result<(), DeployError> {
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
            Ok(())
        } else {
            Err(DeployError::Settings(wrong.join("; ")))
        }
    }

    /// Sends everything that this deployment needs into a folder of its own. Nothing that is used there
    /// changes by it.
    fn send(
        &self,
        plan: &Plan<'_>,
        release: &Tagged,
        deployment: &str,
        env_file: Option<&str>,
        person: &mut dyn Person,
    ) -> Result<(), DeployError> {
        let sent = self.send_all(plan, release, deployment, env_file, person);
        if sent.is_err() {
            // Only tidying up, and the connection may be gone: the next deployment does it too.
            drop(self.quiet(&self.remote(&format!(
                "rm -rf {}",
                arrival(&self.stack.environment, deployment)
            ))));
        }
        sent
    }

    fn send_all(
        &self,
        plan: &Plan<'_>,
        release: &Tagged,
        deployment: &str,
        env_file: Option<&str>,
        person: &mut dyn Person,
    ) -> Result<(), DeployError> {
        person.show(&format!("\nSending the files of {}.", release.tag));
        // In a folder of a repository, `git archive` takes that folder only. Files that git does not
        // know, such as the env file, are never in it.
        self.put(
            &format!("git archive --format=tar {}", quoted(&release.revision)),
            deployment,
            "release.tar",
            // With the rights that the user there gives to new files.
            "umask \"$usual\"; mkdir files && tar -x -C files -f release.tar && rm release.tar",
            "the files",
        )?;
        let file = |path: &Path| format!("cat {}", quoted(&path.to_string_lossy()));
        if let Some(path) = env_file {
            person.show(&format!("Sending {path}."));
            let local = self.stack.path(Path::new(path));
            self.put(&file(&local), deployment, "env", "true", "the settings")?;
        }
        if let Some(program) = plan.program {
            person.show("Sending orcargo.");
            let program = std::path::absolute(program)
                .map_err(|error| DeployError::Server(format!("cannot use the program: {error}")))?;
            let finish = "chmod 755 program";
            self.put(&file(&program), deployment, "program", finish, "orcargo")?;
        }
        Ok(())
    }

    /// Sends what a line here writes into a file of the deployment, and lets `finish` work on it there. A
    /// stream that did not arrive as a whole is thrown away.
    fn put(
        &self,
        source: &str,
        deployment: &str,
        name: &str,
        finish: &str,
        what: &str,
    ) -> Result<(), DeployError> {
        let folder = quoted(self.folder);
        let arrival = arrival(&self.stack.environment, deployment);
        let length = WHOLE.len();
        let receive = self.anywhere(&format!(
            "mkdir -p {folder} && cd {folder} && mkdir -p {deploys} || exit 1\n\
             usual=$(umask); umask 077\n\
             mkdir -p {arrival} && cd {arrival} && cat > part || exit 1\n\
             if [ \"$(tail -c {length} part)\" != {WHOLE} ]; then rm -f part; echo 'not everything arrived' >&2; exit 1; fi\n\
             head -c $(($(wc -c < part) - {length})) part > {name} && rm part || exit 1\n\
             {finish}",
            deploys = deploys(&self.stack.environment),
        ));
        self.must(
            &format!("{{ {source} && printf %s {WHOLE}; }} | {receive}"),
            &format!("sending {what}"),
        )
        .map(drop)
        .map_err(|error| match error {
            DeployError::Server(said) => {
                DeployError::Server(format!("{said}. Nothing that is used there was changed"))
            }
            error => error,
        })
    }

    /// Starts the work on the server, apart from this connection. The Orcargo there takes the lock, puts the
    /// files into their places, checks, and compares the images with the reviewed digests before the
    /// database can change.
    fn start(
        &self,
        action: &str,
        review: &Review,
        deployment: &str,
        despite: Option<&Reason>,
    ) -> Result<(), DeployError> {
        let arrival = arrival(&self.stack.environment, deployment);
        let version = &review.version;
        let expected: String = review
            .images
            .iter()
            .filter_map(|image| {
                let digest = image.digest.as_ref()?;
                Some(format!(
                    " --expect {}",
                    quoted(&format!("{}={digest}", image.service))
                ))
            })
            .collect();
        let despite = despite
            .map(|reason| format!(" --override={}", quoted(&reason.to_string())))
            .unwrap_or_default();
        let script = format!(
            "program={arrival}/program\n\
             [ -x \"$program\" ] || program=./.orcargo/orcargo\n\
             [ -x \"$program\" ] || program=$(command -v orcargo) \
             || {{ echo 'orcargo is not on the server; send it with --program <file>' >&2; exit 1; }}\n\
             \"$program\" --version >/dev/null || exit 1\n\
             set -- --release {deployment}{expected}{despite}\n\
             \"$program\" {action} {version} \"$@\" --help >/dev/null 2>&1 || {{ echo {too_old} >&2; exit 1; }}\n\
             {begin}",
            too_old = quoted(TOO_OLD),
            begin = begin(&self.stack.environment, deployment, action, version),
        );
        self.must(&self.remote(&script), "starting on the server")
            .map(drop)
    }

    /// Shows what the server writes about its last deployment until it has finished.
    ///
    /// # Errors
    /// When the deployment has not started, the log cannot be followed, or the deployment failed.
    pub fn follow(&self, person: &mut dyn Person) -> Result<(), DeployError> {
        self.follow_one(None, person)
    }

    fn follow_one(
        &self,
        deployment: Option<&str>,
        person: &mut dyn Person,
    ) -> Result<(), DeployError> {
        let line = |script: &str| self.anywhere(script);
        let environment = &self.stack.environment;
        follow(
            self.machine,
            &line,
            self.folder,
            environment,
            deployment,
            person,
        )
    }

    /// Moves the server to a version with a key that may do only that: no file goes there, and the review of a
    /// deployment is not possible, as the key cannot look at the server with a script.
    ///
    /// # Errors
    /// When there is no such release, the person says no, or the server did not finish it.
    pub fn move_with_key(
        &self,
        version: &Version,
        person: &mut dyn Person,
    ) -> Result<(), DeployError> {
        let release = self.tagged(version)?;
        let Some(config) = self.prepare(&release.revision, false)?.config else {
            return Err(DeployError::Settings(format!(
                "the settings file of {} cannot be read",
                release.tag
            )));
        };
        let settings = self.settings_of(Some(&config));
        let name = self.stack.file.file_name().unwrap_or_default();
        let own = self.file_of(&release.revision, &name.to_string_lossy())?;
        let compose = self.compose_of(&release.revision, settings)?;
        if compose.is_none() && deploy_key::inside(settings).is_some() {
            return Err(DeployError::Settings(format!(
                "the Compose file is not among the files of {}",
                release.tag
            )));
        }
        person.show(&format!(
            "\n{}, {}: version {version} on {}, with the files and steps that are there. No file is sent.",
            self.stack.name, self.stack.environment, self.address
        ));
        if !person.agrees("The stack may stop. Go on?") {
            return Err(DeployError::Refused);
        }
        let files = Fingerprint::of(&own.unwrap_or_default(), compose.as_deref());
        self.with_key(
            &Request::Update {
                version: version.clone(),
                files: Some(files),
            },
            person,
        )
    }

    /// Shows the last deployment with a key that may only change the version.
    ///
    /// # Errors
    /// When there is none, it failed, or the server cannot be reached.
    pub fn follow_with_key(&self, person: &mut dyn Person) -> Result<(), DeployError> {
        self.with_key(&Request::Follow, person)
    }

    fn with_key(&self, request: &Request, person: &mut dyn Person) -> Result<(), DeployError> {
        let line = self.ssh(&request.to_string());
        let good = self.machine.step(&line, &[], &mut |text| {
            person.show(&probe::clean(&Settings::default(), text));
        })?;
        good.then_some(()).ok_or(DeployError::WithKey)
    }
}

/// Where the deployments of an environment arrive, from the folder of the stack; a word for a shell.
fn deploys(environment: &str) -> String {
    quoted(&format!(".orcargo/{environment}/deploy"))
}

/// The folder of one deployment.
pub(crate) fn arrival(environment: &str, deployment: &str) -> String {
    format!("{}/{deployment}", deploys(environment))
}

/// Shell that starts the work of a deployment in a session of its own, in the folder of the stack. `$program` is
/// the Orcargo that does it, and what `set --` left are its further options.
pub(crate) fn begin(
    environment: &str,
    deployment: &str,
    action: &str,
    version: &Version,
) -> String {
    let work = format!(
        "ORCARGO_DEPLOYMENT={deployment} ORCARGO_DETACHED=1 \"$0\" {action} {version} --env {} --yes \"$@\"; echo \"{END}$?\"",
        quoted(environment)
    );
    format!(
        "(umask 077; : > {arrival}/log && echo {deployment} > {deploys}/started) || exit 1\n\
         setsid sh -c {work} \"$program\" \"$@\" > {arrival}/log 2>&1 < /dev/null &\n\
         echo $! > {arrival}/pid",
        arrival = arrival(environment, deployment),
        deploys = deploys(environment),
        work = quoted(&work),
    )
}

/// Shows what a deployment writes until it has finished; without a number, the last one that was started.
/// `line` makes the line that runs a script where the stack is.
pub(crate) fn follow(
    machine: &dyn Machine,
    line: &dyn Fn(&str) -> String,
    folder: &str,
    environment: &str,
    deployment: Option<&str>,
    person: &mut dyn Person,
) -> Result<(), DeployError> {
    let place = folder;
    let folder = quoted(place);
    let deploys = deploys(environment);
    let number = deployment.map_or_else(
        || format!("$(cat {deploys}/started 2>/dev/null)"),
        str::to_owned,
    );
    // Somebody who only looks must see which deployment it is: it can be an earlier one.
    let name = if deployment.is_none() {
        "echo \"The last deployment started there is $number.\"\n"
    } else {
        ""
    };
    let script = format!(
        "[ -d {folder} ] || {{ echo '{FOLLOW}missing'; exit 0; }}\n\
         cd {folder} || exit 1\n\
         number={number}; at={deploys}/$number\n\
         [ -n \"$number\" ] && [ -s \"$at/pid\" ] || {{ echo '{FOLLOW}missing'; exit 0; }}\n\
         [ -r \"$at/log\" ] || exit 1\n\
         {ALIVE}\
         ended() {{ tail -n 1 \"$at/log\" | grep -q '^{END}'; }}\n\
         echo '{FOLLOW}ready'\n\
         {name}\
         tail -n +1 -f \"$at/log\" & tail=$!\n\
         trap 'kill $tail 2>/dev/null' EXIT; trap 'exit 1' HUP TERM PIPE\n\
         while ! ended && alive \"$at\" \"$number\" && kill -0 $tail 2>/dev/null; do sleep 1; done\n\
         sleep 1"
    );
    let mut status = Follow::Connecting;
    machine.step(&line(&script), &[], &mut |text| {
        let text = probe::clean(&Settings::default(), text);
        match (&status, text.strip_prefix(FOLLOW), text.strip_prefix(END)) {
            (Follow::Connecting, Some("missing"), _) => status = Follow::NotDeployed,
            (Follow::Connecting, Some("ready"), _) => status = Follow::Reading,
            (Follow::Reading, _, Some(end)) => status = Follow::Finished(end.trim() == "0"),
            _ => person.show(&text),
        }
    })?;
    match status {
        Follow::Connecting => Err(DeployError::CannotFollow(place.to_owned())),
        Follow::NotDeployed => Err(DeployError::NoDeployment {
            environment: environment.to_owned(),
            folder: place.to_owned(),
        }),
        Follow::Reading => Err(DeployError::Lost),
        Follow::Finished(true) => Ok(()),
        Follow::Finished(false) => Err(DeployError::Failed(place.to_owned())),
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
