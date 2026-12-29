//! What a deployment would bring to a server, before anything is sent: the images with their digests, what
//! changes in the declarations, and what could not be known. Its id stands for all of that, so an
//! agreement to one review is no agreement to another release.

pub(crate) mod look;
pub(crate) mod source;

use std::collections::BTreeMap;

use data_encoding::HEXLOWER;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest as _, Sha256};

use crate::manifest::{Change, Field, Manifest};
use crate::probe;
use crate::progress::Artifact;
use crate::report::{Finding, Outcome};
use crate::rules;
use crate::settings::Settings;
use crate::text::ProgramText;
use crate::version::Version;
use look::{fits, Look, Registry, Running, Same};
use source::{names_in, shown, Declared, Source};

/// What a deployment would do, as far as it can be known.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Review {
    /// SHA-256 over everything here but the time and the free text; see [`Review::content`].
    pub id: String,
    /// When it was made, in seconds since 1970.
    pub observed: u64,
    /// The name of the environment.
    pub environment: String,
    /// The SSH address.
    pub address: String,
    /// The folder on the server.
    pub folder: String,
    /// The version to bring.
    pub version: Version,
    /// Its git tag.
    pub tag: String,
    /// The full commit of the tag.
    pub revision: String,
    /// Whether it is the first start of a new server.
    pub first: bool,
    /// The version the env file on the server names now.
    pub active: Option<Version>,
    /// The platform of the server's Docker, such as `linux/arm64`.
    pub platform: Option<String>,
    /// The images of the services that take part, by the names of the services.
    pub images: Vec<Image>,
    /// How the declarations differ from those on the server.
    pub changes: Option<Changes>,
    /// Why `changes` is not known.
    pub changes_reason: Option<ProgramText>,
    /// How tightly the images that will run are tied to this review.
    pub bound: Bound,
    /// Why they are not tied more tightly.
    pub bound_reason: Option<ProgramText>,
    /// How many steps an update has; nothing for a first start or when it is not known.
    pub steps: Option<Steps>,
    /// Whether a command that makes a backup is configured.
    pub backup: bool,
    /// How each thing that was looked at stands.
    pub findings: Vec<Finding>,
}

/// How tightly the images that will run are tied to the reviewed digests.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Bound {
    /// The Orcargo on the server compares them before the database can change.
    Enforced,
    /// Another image is found only after the deployment.
    DetectedAfter,
    /// At least one digest is not known.
    NotBound,
}

/// The image of one service.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Image {
    /// The service.
    pub service: String,
    /// The name of its image. A variable other than the version stays a variable: it can hold a value of a
    /// setting.
    pub reference: String,
    /// What the registry gives for that name now.
    pub digest: Option<String>,
    /// What the service runs now.
    pub running: Option<String>,
    /// Whether it is for the platform of the server.
    pub platform_ok: Option<bool>,
    /// Why the digest is not known.
    pub reason: Option<ProgramText>,
}

/// The difference between two sets of declarations, in names only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Changes {
    /// New services.
    pub added: Vec<String>,
    /// Services that go away.
    pub removed: Vec<String>,
    /// Services that stay and differ.
    pub changed: Vec<Parts>,
    /// What cannot be compared from the declarations alone.
    pub unresolved: Vec<Parts>,
    /// Variables that only the new Compose file reads.
    pub variables_added: Vec<String>,
    /// Variables that only the present one reads.
    pub variables_removed: Vec<String>,
}

/// Parts of one service.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Parts {
    /// The service.
    pub service: String,
    /// Which parts.
    pub fields: Vec<Field>,
}

/// How many steps an update has.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Steps {
    /// Before the database can change.
    pub before_migrate: usize,
    /// Those that can change the database.
    pub migrate: usize,
    /// After it.
    pub after_migrate: usize,
}

/// Which release goes where; what is known without the server.
pub(crate) struct Target<'a> {
    pub(crate) environment: &'a str,
    pub(crate) address: &'a str,
    pub(crate) folder: &'a str,
    pub(crate) version: &'a Version,
    pub(crate) tag: &'a str,
    pub(crate) revision: &'a str,
    pub(crate) first: bool,
    /// The setting of the version, when the settings file names one.
    pub(crate) setting: Option<&'a str>,
    /// Without an env file on the server: the one that goes along holds the version alone.
    pub(crate) bare: bool,
    pub(crate) steps: Option<Steps>,
    pub(crate) backup: bool,
}

const NO_VERSION: &str = "how the env file writes the version is not known";

/// Whether an image can be asked for with the env file that is on the server, or without one.
fn askable(declared: &Declared, target: &Target<'_>, there: bool) -> bool {
    let names = declared.image.as_deref().map(names_in).unwrap_or_default();
    there
        || names
            .iter()
            .all(|name| target.bare && target.setting == Some(name.as_str()))
}

impl Review {
    /// Puts together what the release says and what the server answered. `findings` are those made before.
    pub(crate) fn new(
        target: &Target<'_>,
        source: Result<&Source, &'static str>,
        server: &Look,
        mut findings: Vec<Finding>,
        observed: u64,
    ) -> Result<Self, serde_json::Error> {
        let there = server.fact("env").is_some();
        let form = server.fact("form").unwrap_or("missing");
        let platform = server.platform();
        findings.push(match &platform {
            Some(platform) => Finding::new("platform", Outcome::Ok, platform.clone()),
            None => Finding::new(
                "platform",
                Outcome::Unknown,
                "Docker on the server did not say it",
            ),
        });
        if let (true, Some(setting)) = (there, target.setting) {
            findings.extend(version_problem(form, setting));
        }
        let running = server.running();
        let mut images = Vec::new();
        let mut changes = Err("the Compose file of the release cannot be read here");
        match source {
            Ok(source) => {
                findings.extend(variables(source, server, there));
                let overridden = server.fact("override").is_some();
                let about = Images {
                    target,
                    server,
                    running: running.as_ref(),
                    platform: platform.as_deref(),
                    resolved: server.images().unwrap_or_default(),
                    there,
                    form,
                    overridden,
                };
                let (all, found) = about.of(source);
                images = all;
                findings.extend(found);
                changes = if overridden {
                    Err("an override file on the server also counts, and git does not know it")
                } else {
                    declarations(source, server)
                };
            }
            Err(reason) => findings.push(Finding::new("images", Outcome::Unknown, reason)),
        }
        findings.push(match &changes {
            Ok(_) => Finding::new(
                "changes",
                Outcome::Ok,
                "compared with the Compose file on the server",
            ),
            Err(reason) => Finding::new("changes", Outcome::Unknown, *reason),
        });
        if running.is_none() {
            findings.push(Finding::new(
                "running",
                Outcome::Unknown,
                "Docker on the server did not say what runs",
            ));
        }
        if target.first && running.is_some_and(|running| running.any()) {
            findings.push(Finding::new(
                "first start",
                Outcome::Warn,
                "the stack runs there already, and a first start refuses that",
            ));
        }
        let (changes, reason) = match changes {
            Ok(changes) => (Some(changes), None),
            Err(reason) => (None, Some(reason.into())),
        };
        let (bound, bound_reason) = bound(&images, server);
        let mut review = Self {
            id: String::new(),
            observed,
            environment: target.environment.to_owned(),
            address: target.address.to_owned(),
            folder: target.folder.to_owned(),
            version: target.version.clone(),
            tag: target.tag.to_owned(),
            revision: target.revision.to_owned(),
            first: target.first,
            active: server.fact("active").and_then(|text| text.parse().ok()),
            platform,
            images,
            changes,
            changes_reason: reason,
            bound,
            bound_reason: bound_reason.map(Into::into),
            steps: target.steps,
            backup: target.backup,
            findings,
        };
        review.id = HEXLOWER.encode(&Sha256::digest(review.content()?.to_string().as_bytes()));
        Ok(review)
    }

    /// What the id stands for: everything but the id, the time, and sentences, which can differ between two
    /// looks at the same thing. The keys of an object have one order.
    fn content(&self) -> Result<Value, serde_json::Error> {
        let mut content = serde_json::to_value(self)?;
        let without = |value: &mut Value, names: &[&str]| {
            if let Some(object) = value.as_object_mut() {
                for name in names {
                    object.remove(*name);
                }
            }
        };
        without(
            &mut content,
            &["id", "observed", "changes_reason", "bound_reason"],
        );
        for (list, name) in [("images", "reason"), ("findings", "detail")] {
            for one in content
                .get_mut(list)
                .and_then(Value::as_array_mut)
                .into_iter()
                .flatten()
            {
                without(one, &[name]);
            }
        }
        Ok(content)
    }

    /// What must be fixed before this can work, or nothing.
    #[must_use]
    pub fn failure(&self) -> Option<String> {
        self.failure_beside("")
    }

    /// The same, without the finding with this label.
    pub(crate) fn failure_beside(&self, label: &str) -> Option<String> {
        let wrong: Vec<_> = self
            .findings
            .iter()
            .filter(|finding| finding.outcome == Outcome::Fail && finding.label != label)
            .map(|finding| format!("{}: {}", finding.label, finding.detail))
            .collect();
        (!wrong.is_empty()).then(|| wrong.join("; "))
    }

    /// What the rules of the environment say against this release, or nothing.
    pub(crate) fn refused(&self) -> Option<&str> {
        self.findings
            .iter()
            .find(|finding| finding.label == rules::LABEL && finding.outcome == Outcome::Fail)
            .map(|finding| finding.detail.as_str())
    }

    /// What differs between this review and a later one, in a few words each.
    #[must_use]
    pub fn differences(&self, later: &Self) -> Vec<String> {
        let mut said = Vec::new();
        if self.revision != later.revision {
            said.push(format!(
                "{} is now commit {}, and was {}",
                later.tag, later.revision, self.revision
            ));
        }
        let version = |version: &Option<Version>| {
            version
                .as_ref()
                .map_or("not known".to_owned(), Version::to_string)
        };
        if self.active != later.active {
            said.push(format!(
                "the version on the server is now {}, and was {}",
                version(&later.active),
                version(&self.active)
            ));
        }
        let before: BTreeMap<_, _> = self.images.iter().map(|one| (&one.service, one)).collect();
        let after: BTreeMap<_, _> = later.images.iter().map(|one| (&one.service, one)).collect();
        for (service, image) in &after {
            let Some(old) = before.get(service) else {
                said.push(format!("{service} is new"));
                continue;
            };
            let known =
                |digest: &Option<String>| digest.as_deref().unwrap_or("not known").to_owned();
            if old.reference != image.reference {
                said.push(format!("{service} has the image {}", image.reference));
            }
            if old.digest != image.digest {
                said.push(format!(
                    "the image of {service} is now {}, and was {}",
                    known(&image.digest),
                    known(&old.digest)
                ));
            }
            if old.running != image.running {
                said.push(format!("{service} now runs {}", known(&image.running)));
            }
        }
        for service in before
            .keys()
            .filter(|service| !after.contains_key(*service))
        {
            said.push(format!("{service} is gone"));
        }
        for (differs, what) in [
            (
                (&self.environment, &self.address, &self.folder)
                    != (&later.environment, &later.address, &later.folder),
                "where it goes",
            ),
            (self.version != later.version, "the version to bring"),
            (self.first != later.first, "whether it is a first start"),
            (
                self.platform != later.platform,
                "the platform of the server",
            ),
            (
                self.changes != later.changes,
                "the differences with the Compose file on the server",
            ),
            (
                self.bound != later.bound,
                "how the images are tied to the review",
            ),
            (
                (self.steps, self.backup) != (later.steps, later.backup),
                "the steps",
            ),
        ] {
            if differs {
                said.push(format!("{what} changed"));
            }
        }
        for finding in &later.findings {
            let same = |old: &&Finding| old.label == finding.label;
            let old = self.findings.iter().find(same);
            if said.is_empty() && old.map(|old| old.outcome) != Some(finding.outcome) {
                said.push(format!("{}: {}", finding.label, finding.detail));
            }
        }
        if said.is_empty() && self.id != later.id {
            said.push("something that was looked at gave another answer".to_owned());
        }
        said
    }

    /// Compares what runs after the deployment with what was reviewed, and says what does not match.
    /// `finishes` are the services that do their work and stop, so they may be gone.
    pub(crate) fn compare(
        &self,
        running: Option<&Running>,
        finishes: &[String],
    ) -> (Artifact, Vec<String>) {
        let Some(running) = running else {
            return (
                Artifact::Unknown,
                vec!["Docker on the server did not say what runs".to_owned()],
            );
        };
        let mut said = Vec::new();
        let (mut differs, mut unknown, mut same) = (false, false, false);
        for image in &self.images {
            let service = &image.service;
            let found = image
                .digest
                .as_deref()
                .map_or(Same::Unknown, |digest| running.compare(service, digest));
            match found {
                Same::Yes => same = true,
                Same::Nothing if finishes.contains(service) => {}
                Same::No => {
                    differs = true;
                    said.push(format!(
                        "{service} runs another image than the reviewed one"
                    ));
                }
                Same::Unknown | Same::Nothing => {
                    unknown = true;
                    said.push(format!("the image of {service} could not be compared"));
                }
            }
        }
        let artifact = if differs {
            Artifact::Differs
        } else if unknown || !same {
            Artifact::Unknown
        } else {
            Artifact::Matches
        };
        (artifact, said)
    }

    /// The review as text for a terminal.
    #[must_use]
    pub fn text(&self) -> String {
        let mut text = String::new();
        let mut line = |name: &str, value: &str| {
            text.push_str(format!("  {name:<12} {value}").trim_end());
            text.push('\n');
        };
        line(
            "release",
            &format!("{}, commit {}", self.tag, self.revision),
        );
        line("server", &format!("{}, {}", self.address, self.folder));
        let active = self
            .active
            .as_ref()
            .map_or("not known".to_owned(), Version::to_string);
        line("runs now", &active);
        line("platform", self.platform.as_deref().unwrap_or("not known"));
        if let Some(steps) = self.steps {
            line(
                "steps",
                &format!(
                    "{} before the migration, {} that can change the database, {} after",
                    steps.before_migrate, steps.migrate, steps.after_migrate
                ),
            );
        }
        line(
            "backup",
            if self.backup {
                "a backup command is configured"
            } else {
                "no backup command is configured"
            },
        );
        for image in &self.images {
            line(&image.service, &image.reference);
            let digest =
                |digest: &Option<String>| digest.as_deref().unwrap_or("not known").to_owned();
            line("", &format!("brings {}", digest(&image.digest)));
            line("", &format!("runs   {}", digest(&image.running)));
        }
        let reason = self.bound_reason.as_deref().unwrap_or_default();
        line(
            "images are",
            &match self.bound {
                Bound::Enforced => {
                    "compared with this review before the database can change".to_owned()
                }
                Bound::DetectedAfter => {
                    format!("compared with this review only afterwards: {reason}")
                }
                Bound::NotBound => format!("NOT tied to this review: {reason}"),
            },
        );
        if let Some(changes) = &self.changes {
            changes.lines(&mut line);
        }
        for finding in &self.findings {
            let mark = match finding.outcome {
                Outcome::Ok => "ok",
                Outcome::Unknown => "?",
                Outcome::Warn => "warn",
                Outcome::Fail => "FAIL",
            };
            line(mark, &format!("{}: {}", finding.label, finding.detail));
        }
        line("review", &self.id);
        text
    }
}

fn bound(images: &[Image], server: &Look) -> (Bound, Option<String>) {
    let open: Vec<_> = images
        .iter()
        .filter(|image| image.digest.is_none())
        .map(|image| image.service.as_str())
        .collect();
    if images.is_empty() {
        (Bound::NotBound, Some("no image is known".to_owned()))
    } else if !open.is_empty() {
        let reason = format!("the digest is not known for {}", open.join(", "));
        (Bound::NotBound, Some(reason))
    } else if server.fact("expect").is_some() {
        (Bound::Enforced, None)
    } else {
        let reason = if server.fact("orcargo").is_some() {
            "the Orcargo on the server is too old to compare them before"
        } else {
            "there is no Orcargo on the server yet"
        };
        (Bound::DetectedAfter, Some(reason.to_owned()))
    }
}

fn version_problem(form: &str, setting: &str) -> Option<Finding> {
    let (outcome, detail) = match form {
        "missing" => (Outcome::Fail, format!("the env file on the server has no `{setting}`")),
        "unclear" => (
            Outcome::Fail,
            format!("`{setting}` on the server must hold a version, or an image with its version, and no digest"),
        ),
        "unreadable" => (Outcome::Unknown, "the env file on the server cannot be read".to_owned()),
        _ => return None,
    };
    Some(Finding::new("version", outcome, detail))
}

fn variables(source: &Source, server: &Look, there: bool) -> Option<Finding> {
    // Without an env file there, the finding about that file says what happens.
    if !there {
        return None;
    }
    let (needed, empty) = server.missing(&source.variables);
    let list = |names: std::collections::BTreeSet<String>| {
        names.into_iter().collect::<Vec<_>>().join(", ")
    };
    Some(if !needed.is_empty() {
        let detail = format!(
            "the release cannot do without {}, which the server does not have",
            list(needed)
        );
        Finding::new("settings", Outcome::Fail, detail)
    } else if server.services().is_none() {
        Finding::new(
            "settings",
            Outcome::Unknown,
            "Docker Compose on the server could not read the release with the settings there",
        )
    } else if !empty.is_empty() {
        let detail = format!(
            "the release reads {}, which the server does not have",
            list(empty)
        );
        Finding::new("settings", Outcome::Warn, detail)
    } else {
        Finding::new(
            "settings",
            Outcome::Ok,
            "Docker Compose on the server misses no setting for this release",
        )
    })
}

fn declarations(source: &Source, server: &Look) -> Result<Changes, &'static str> {
    if source.other_files {
        return Err("the release takes parts of its Compose file from other files");
    }
    if server.fact("compose").is_none() {
        return Err("there is no Compose file on the server yet");
    }
    let unread = |_| "the declarations could not be read";
    let current = Manifest::declared(server.model("current")?).map_err(unread)?;
    let target = Manifest::declared(server.model("target")?).map_err(unread)?;
    let plan = target.plan(&current);
    let owned = |names: &[&str]| names.iter().map(|name| (*name).to_owned()).collect();
    let mut changes = Changes {
        added: Vec::new(),
        removed: Vec::new(),
        changed: Vec::new(),
        unresolved: Vec::new(),
        variables_added: owned(&plan.variables_added),
        variables_removed: owned(&plan.variables_removed),
    };
    for (service, fields) in plan.unresolved {
        let service = service.to_owned();
        changes.unresolved.push(Parts { service, fields });
    }
    for change in plan.changes {
        match change {
            Change::Added { service } => changes.added.push(service.to_owned()),
            Change::Removed { service } => changes.removed.push(service.to_owned()),
            Change::Changed { service, fields } => {
                let service = service.to_owned();
                changes.changed.push(Parts { service, fields });
            }
        }
    }
    Ok(changes)
}

impl Changes {
    fn lines(&self, line: &mut impl FnMut(&str, &str)) {
        let parts = |parts: &[Parts]| {
            let one = |part: &Parts| {
                let fields: Vec<_> = part.fields.iter().map(|field| field.word()).collect();
                format!("{} ({})", part.service, fields.join(", "))
            };
            parts.iter().map(one).collect::<Vec<_>>().join(", ")
        };
        let all = [
            ("added", self.added.join(", ")),
            ("removed", self.removed.join(", ")),
            ("changed", parts(&self.changed)),
            ("unresolved", parts(&self.unresolved)),
            ("reads now", self.variables_added.join(", ")),
            ("not anymore", self.variables_removed.join(", ")),
        ];
        for (name, value) in all.iter().filter(|(_, value)| !value.is_empty()) {
            line(name, value);
        }
    }
}

/// Everything that the judgement about an image needs.
struct Images<'a> {
    target: &'a Target<'a>,
    server: &'a Look,
    running: Option<&'a Running>,
    platform: Option<&'a str>,
    /// The names with every variable filled in, by service. They can hold values of settings.
    resolved: BTreeMap<String, String>,
    there: bool,
    form: &'a str,
    overridden: bool,
}

impl Images<'_> {
    fn of(&self, source: &Source) -> (Vec<Image>, Vec<Finding>) {
        // Compose says which profiles are on. Without its answer, those without a profile take part.
        let active = self
            .server
            .services()
            .unwrap_or_else(|| source.without_profiles());
        let mut findings = Vec::new();
        if source.other_files {
            findings.push(Finding::new(
                "services",
                Outcome::Unknown,
                "the release takes parts of its Compose file from other files; those are not in this review",
            ));
        }
        let images = source
            .services
            .iter()
            .filter(|(name, _)| active.contains(name.as_str()))
            .map(|(name, declared)| {
                let (image, outcome, detail) = self.one(name, declared);
                findings.push(Finding::new(format!("image {name}"), outcome, detail));
                image
            })
            .collect();
        (images, findings)
    }

    fn one(&self, service: &str, declared: &Declared) -> (Image, Outcome, String) {
        let template = declared.image.as_deref();
        let version = self.target.version.to_string();
        // Only a version that stands alone is no secret; an image with its version stays a variable.
        let known = self
            .target
            .setting
            .filter(|_| self.form == "bare")
            .map(|setting| (setting, version.as_str()));
        let reference = template.map_or_else(|| "not known".to_owned(), |text| shown(text, known));
        let (digest, platform_ok, outcome, detail) = match self.asked(service, declared, &reference)
        {
            Ok((digest, platform_ok)) => {
                let platform = self.platform.unwrap_or("the server");
                let (outcome, detail) = match (digest.is_some(), platform_ok) {
                    (_, Some(false)) => (Outcome::Fail, format!("the image is not for {platform}")),
                    (false, _) => (
                        Outcome::Unknown,
                        "only a server with docker buildx tells the digest of an image for several platforms"
                            .to_owned(),
                    ),
                    (true, None) => (
                        Outcome::Unknown,
                        format!("the registry has it; whether it runs on {platform} is not sure"),
                    ),
                    (true, Some(true)) => (Outcome::Ok, format!("the registry has it, for {platform}")),
                };
                (digest, platform_ok, outcome, detail)
            }
            Err((outcome, reason)) => (None, None, outcome, reason),
        };
        let running = self
            .running
            .and_then(|running| running.digest(service, digest.as_deref()));
        let image = Image {
            service: service.to_owned(),
            reference,
            running,
            platform_ok,
            reason: digest.is_none().then(|| detail.clone().into()),
            digest,
        };
        (image, outcome, detail)
    }

    /// The digest and whether the platform fits, or why neither is known.
    fn asked(
        &self,
        service: &str,
        declared: &Declared,
        reference: &str,
    ) -> Result<(Option<String>, Option<bool>), (Outcome, String)> {
        let unknown = |reason: &str| Err((Outcome::Unknown, reason.to_owned()));
        if let Some(reason) = declared.elsewhere {
            return unknown(reason);
        }
        if self.overridden {
            return unknown("an override file on the server can name another image");
        }
        if !askable(declared, self.target, self.there) {
            return unknown(
                "the server has no env file yet, so the whole name of the image is not known",
            );
        }
        let versioned = self.target.setting.is_some_and(|setting| {
            declared
                .image
                .as_deref()
                .is_some_and(|image| names_in(image).contains(setting))
        });
        if versioned && !matches!(self.form, "bare" | "image") {
            return unknown(NO_VERSION);
        }
        let Some(resolved) = self.resolved.get(service) else {
            return unknown("Docker Compose on the server could not tell the name of the image");
        };
        match self.server.registry(resolved) {
            Registry::Found { digest, platforms } => {
                let wanted = match &declared.platform {
                    Some(own) if own.contains('$') => None,
                    Some(own) => Some(own.as_str()),
                    None => self.platform,
                };
                Ok((digest, wanted.and_then(|wanted| fits(&platforms, wanted))))
            }
            Registry::Said(said) => Err(refused(&said, resolved == reference)),
            Registry::Nothing => unknown("the registry was not asked"),
        }
    }
}

/// What an error of a registry means. Its text is shown only when the name of the image holds no setting.
fn refused(said: &str, plain: bool) -> (Outcome, String) {
    let last = said.lines().rev().find(|line| !line.trim().is_empty());
    let last = last.unwrap_or_default().trim().to_ascii_lowercase();
    if last.ends_with(": not found")
        || last.contains("no such manifest")
        || last.contains("manifest unknown")
        || last.contains("manifest_unknown")
    {
        return (
            Outcome::Fail,
            "the registry does not have this image".to_owned(),
        );
    }
    if last.contains("invalid reference format") {
        return (Outcome::Fail, "this is not the name of an image".to_owned());
    }
    let reason = if last.contains("denied") || last.contains("unauthorized") {
        "the registry refused: the image is not there, or the server is not signed in".to_owned()
    } else if plain {
        let said = probe::message_of(&Settings::default(), said);
        format!("the registry could not be asked: {said}")
    } else {
        "the registry could not be asked".to_owned()
    };
    (Outcome::Unknown, reason)
}
