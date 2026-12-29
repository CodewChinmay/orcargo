//! A key of SSH that may do one thing on a server: move one environment to another version, and look at it.
//!
//! Whoever may send the files of a release can run any command there, as a release brings its own steps and
//! its own Compose file. So such a key sends no files. The server uses the files and steps that it has, and
//! what the key asks for is read as a [`Request`] and never given to a shell.

use std::fmt;
use std::path::{Component, Path};
use std::str::FromStr;

use data_encoding::{BASE64, HEXLOWER};
use sha2::{Digest as _, Sha256};
use thiserror::Error;

use crate::config::{Environment, Stack};
use crate::deploy::{self, quoted, DeployError};
use crate::history::DeploymentId;
use crate::machine::Machine;
use crate::update::Person;
use crate::version::Version;

/// What a laptop writes before a request, so that a server where the key is not bound says that there is no
/// such command, and runs nothing.
pub(crate) const WORD: &str = "orcargo-key";
/// No request is longer.
const LONGEST: usize = 512;
/// The kinds of keys that OpenSSH takes, without certificates.
const KINDS: [&str; 7] = [
    "ssh-ed25519",
    "sk-ssh-ed25519@openssh.com",
    "ecdsa-sha2-nistp256",
    "ecdsa-sha2-nistp384",
    "ecdsa-sha2-nistp521",
    "sk-ecdsa-sha2-nistp256@openssh.com",
    "ssh-rsa",
];

/// Why a key cannot be made, or does not do what is asked.
#[derive(Debug, Error)]
pub enum KeyError {
    /// The name could be read as something else.
    #[error("name the key with 1 to 40 letters, digits, dots, dashes and underscores, such as ci")]
    Name,
    /// Not the public half of a key.
    #[error("this is not one public key; give the file that ends in .pub, such as ~/.ssh/ci.pub")]
    Public,
    /// The private half was given.
    #[error("this is the PRIVATE key; it stays where it is. Give the file that ends in .pub")]
    Private,
    /// The line cannot name this path safely.
    #[error("{0} has a quote, a backslash or a control character in its path, so no key can be bound to it")]
    Path(String),
    /// The environment cannot be moved to another version.
    #[error("this environment cannot be updated: {0}")]
    Settings(&'static str),
    /// Something else than a request.
    #[error(
        "this key opens no shell. It may only: status, status --json, follow, update <version>. \
         From a laptop: orcargo deploy <version> --version-only. Files are sent with another key"
    )]
    Request,
    /// The release has other files than the server.
    #[error(
        "orcargo.yaml or the Compose file of this release is not the one on the server, and this key sends no files. \
         Nothing was changed. Deploy this version once with a key that may send files"
    )]
    Files,
    /// A file cannot be read.
    #[error("cannot read {path}: {source}")]
    Read {
        /// The file.
        path: String,
        /// What went wrong.
        source: std::io::Error,
    },
    /// The work could not be started or followed.
    #[error(transparent)]
    Deploy(#[from] DeployError),
}

/// The name of a key, as the history shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyName(String);

impl FromStr for KeyName {
    type Err = KeyError;

    fn from_str(text: &str) -> Result<Self, KeyError> {
        let good = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_');
        let fits = (1..=40).contains(&text.len()) && !text.starts_with('-');
        (fits && text.chars().all(good))
            .then(|| Self(text.to_owned()))
            .ok_or(KeyError::Name)
    }
}

impl fmt::Display for KeyName {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// The public half of a key, without its comment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicKey(String);

impl FromStr for PublicKey {
    type Err = KeyError;

    fn from_str(text: &str) -> Result<Self, KeyError> {
        if text.contains("PRIVATE KEY") {
            return Err(KeyError::Private);
        }
        let text = text.trim();
        let mut words = text.split_ascii_whitespace();
        let (Some(kind), Some(data), 1) = (words.next(), words.next(), text.lines().count()) else {
            return Err(KeyError::Public);
        };
        // The data says its kind once more, after four bytes with the length of that.
        let bytes = BASE64
            .decode(data.as_bytes())
            .map_err(|_| KeyError::Public)?;
        let inner = bytes
            .get(4..)
            .and_then(|rest| rest.strip_prefix(kind.as_bytes()));
        if !KINDS.contains(&kind) || inner.is_none_or(<[u8]>::is_empty) {
            return Err(KeyError::Public);
        }
        Ok(Self(format!("{kind} {data}")))
    }
}

/// Stands for `orcargo.yaml` and the Compose file together, so that both sides know that they speak of the same.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fingerprint(String);

impl Fingerprint {
    /// Of these two texts. Without the second, the Compose file is outside the folder of the stack.
    pub(crate) fn of(settings: &str, compose: Option<&str>) -> Self {
        let mut hash = Sha256::new();
        // The length keeps the end of one text from counting as the start of the other.
        hash.update(settings.len().to_string());
        hash.update(if compose.is_some() { "+" } else { "-" });
        hash.update(settings);
        hash.update(compose.unwrap_or_default());
        Self(HEXLOWER.encode(&hash.finalize()))
    }

    /// Of the files that are in their places here.
    fn here(stack: &Stack, machine: &dyn Machine) -> Result<Self, KeyError> {
        let read = |path: &Path| {
            machine.read(path).map_err(|source| KeyError::Read {
                path: path.display().to_string(),
                source,
            })
        };
        let compose = inside(&stack.settings)
            .map(|path| read(&stack.path(path)))
            .transpose()?;
        Ok(Self::of(&read(&stack.file)?, compose.as_deref()))
    }
}

impl FromStr for Fingerprint {
    type Err = KeyError;

    fn from_str(text: &str) -> Result<Self, KeyError> {
        let digit = |byte: u8| matches!(byte, b'0'..=b'9' | b'a'..=b'f');
        (text.len() == 64 && text.bytes().all(digit))
            .then(|| Self(text.to_owned()))
            .ok_or(KeyError::Request)
    }
}

impl fmt::Display for Fingerprint {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// The Compose file, when it stands in the folder of the stack and so belongs to a release.
pub(crate) fn inside(settings: &Environment) -> Option<&Path> {
    let path = &settings.compose_file;
    path.components()
        .all(|part| matches!(part, Component::Normal(_) | Component::CurDir))
        .then_some(path)
}

/// Everything that such a key may ask for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    /// How is the stack?
    Status {
        /// As JSON.
        json: bool,
    },
    /// What does the last deployment do, or did it do?
    Follow,
    /// Go to another version, with the files that are there.
    Update {
        /// The version.
        version: Version,
        /// Only when the files there are these.
        files: Option<Fingerprint>,
    },
}

impl FromStr for Request {
    type Err = KeyError;

    /// Reads the text that SSH was given. Nothing of it is ever read by a shell, and a word that is not known
    /// refuses all of it.
    fn from_str(text: &str) -> Result<Self, KeyError> {
        if text.len() > LONGEST {
            return Err(KeyError::Request);
        }
        let words: Vec<&str> = text.split_ascii_whitespace().collect();
        let words = words.strip_prefix(&[WORD]).unwrap_or(&words);
        let version = |text: &str| text.parse().map_err(|_| KeyError::Request);
        match words {
            ["status"] => Ok(Self::Status { json: false }),
            ["status", "--json"] => Ok(Self::Status { json: true }),
            ["follow"] => Ok(Self::Follow),
            ["update", asked] => Ok(Self::Update {
                version: version(asked)?,
                files: None,
            }),
            ["update", asked, "--files", files] => Ok(Self::Update {
                version: version(asked)?,
                files: Some(files.parse()?),
            }),
            _ => Err(KeyError::Request),
        }
    }
}

impl fmt::Display for Request {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(WORD)?;
        match self {
            Self::Status { json: false } => formatter.write_str(" status"),
            Self::Status { json: true } => formatter.write_str(" status --json"),
            Self::Follow => formatter.write_str(" follow"),
            Self::Update { version, files } => {
                write!(formatter, " update {version}")?;
                match files {
                    Some(files) => write!(formatter, " --files {files}"),
                    None => Ok(()),
                }
            }
        }
    }
}

/// The line for `~/.ssh/authorized_keys` that binds a key to one environment of this stack. `program` is the
/// full path of the Orcargo that answers.
///
/// # Errors
/// When a path cannot stand in that line, or the environment has no update.
pub fn line(
    stack: &Stack,
    program: &Path,
    name: &KeyName,
    key: &PublicKey,
) -> Result<String, KeyError> {
    if stack.settings.update.is_none() || stack.settings.version_setting.is_none() {
        return Err(KeyError::Settings(
            "it needs `update` and `version_setting`",
        ));
    }
    let safe = |text: &str| {
        // OpenSSH reads the line first and a shell after it, and both have their own quotes.
        let bad = |c: char| c.is_control() || matches!(c, '"' | '\'' | '\\');
        if text.contains(bad) {
            return Err(KeyError::Path(text.escape_debug().to_string()));
        }
        Ok(quoted(text))
    };
    let path = |path: &Path| match path.to_str() {
        Some(text) => safe(text),
        None => Err(KeyError::Path(path.display().to_string())),
    };
    // `restrict` also takes every kind of forwarding away, and those that OpenSSH will add later.
    Ok(format!(
        "command=\"{} deploy-key-answer --file {} --env {} --name {name}\",restrict {} orcargo:{name}",
        path(program)?,
        path(&stack.file)?,
        safe(&stack.environment)?,
        key.0,
    ))
}

/// Shows what the last deployment does, for a key.
///
/// # Errors
/// When there is none, or it failed.
pub fn follow(
    stack: &Stack,
    machine: &dyn Machine,
    person: &mut dyn Person,
) -> Result<(), KeyError> {
    Ok(following(stack, machine, None, person)?)
}

fn following(
    stack: &Stack,
    machine: &dyn Machine,
    deployment: Option<&str>,
    person: &mut dyn Person,
) -> Result<(), DeployError> {
    let folder = stack.folder.to_string_lossy();
    let line = str::to_owned;
    deploy::follow(
        machine,
        &line,
        &folder,
        &stack.environment,
        deployment,
        person,
    )
}

/// Starts an update for a key, apart from its connection, and shows it until it has ended.
///
/// # Errors
/// When the files are not the ones the release has, the work cannot be started, or it failed.
pub fn update(
    stack: &Stack,
    machine: &dyn Machine,
    program: &Path,
    name: &KeyName,
    (version, files): (&Version, Option<&Fingerprint>),
    person: &mut dyn Person,
) -> Result<(), KeyError> {
    if let Some(files) = files {
        if Fingerprint::here(stack, machine)? != *files {
            return Err(KeyError::Files);
        }
    }
    let deployment = DeploymentId::random().map_err(DeployError::Random)?;
    let deployment = deployment.as_str();
    let environment = &stack.environment;
    let script = format!(
        "cd {folder} || exit 1\n\
         (umask 077; mkdir -p {arrival}) || exit 1\n\
         program={program}\n\
         set -- --file {file} --deploy-key {name}\n\
         {begin}",
        folder = quoted(&stack.folder.to_string_lossy()),
        arrival = deploy::arrival(environment, deployment),
        program = quoted(&program.to_string_lossy()),
        file = quoted(&stack.file.to_string_lossy()),
        begin = deploy::begin(environment, deployment, "update", version),
    );
    let mut said = Vec::new();
    if !machine
        .step(&script, &[], &mut |text| said.push(text.to_owned()))
        .map_err(DeployError::Run)?
    {
        let said = deploy::message_of_server(&said.join("\n"));
        return Err(DeployError::Server(format!("starting failed: {said}")).into());
    }
    Ok(following(stack, machine, Some(deployment), person)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PUBLIC: &str =
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIAABAgMEBQYHCAkKCwwNDg8QERITFBUWFxgZGhscHR4f";

    #[test]
    fn only_the_known_requests_are_read() {
        let files = "a".repeat(64);
        for (text, same) in [
            ("status", "orcargo-key status"),
            ("orcargo-key status --json", "orcargo-key status --json"),
            ("  follow ", "orcargo-key follow"),
            ("update 1.5.0", "orcargo-key update 1.5.0"),
        ] {
            assert_eq!(text.parse::<Request>().unwrap().to_string(), same);
        }
        let whole = format!("orcargo-key update v1.5.0-rc.1 --files {files}");
        assert_eq!(whole.parse::<Request>().unwrap().to_string(), whole);

        let long = format!("update {}", "1".repeat(LONGEST));
        for text in [
            "",
            "sh",
            "sh -c id",
            "exec sh -c 'cd /srv && id'",
            "status; id",
            "status && id",
            "status\nid",
            "status --env staging",
            "update",
            "update 1.5.0;id",
            "update $(id)",
            "update `id`",
            "update ../1.5.0",
            "update --help",
            "update 1.5.0 --override=now",
            "update 1.5.0 --release 00000000000000000000000000000000",
            "update 1.5.0 --files short",
            "update 1.5.0 --env staging",
            "orcargo-key orcargo-key status",
            "orcargo update 1.5.0",
            "rollback",
            "logs",
            "history",
            "hold --end",
            "internal-sftp",
            "scp -t /etc",
            &long,
        ] {
            let read = text.parse::<Request>();
            assert!(matches!(read, Err(KeyError::Request)), "{text}: {read:?}");
        }
    }

    #[test]
    fn a_name_and_a_public_key_have_one_form() {
        for good in ["ci", "a", "ci-2.main_x"] {
            assert_eq!(good.parse::<KeyName>().unwrap().to_string(), good);
        }
        for bad in ["", "-ci", "a b", "a\"b", "a,b", "a\nb", &"a".repeat(41)] {
            assert!(bad.parse::<KeyName>().is_err(), "{bad:?}");
        }
        let with_comment = format!("{PUBLIC} ann@laptop\n");
        assert_eq!(with_comment.parse::<PublicKey>().unwrap().0, PUBLIC);
        for bad in [
            "",
            "ssh-ed25519",
            "ssh-ed25519 AAAA",
            "ssh-ed25519 not!base64",
            &PUBLIC.replacen("ssh-ed25519", "ssh-rsa", 1),
            &format!("restrict {PUBLIC}"),
            &format!("{PUBLIC}\n{PUBLIC}"),
        ] {
            assert!(
                matches!(bad.parse::<PublicKey>(), Err(KeyError::Public)),
                "{bad}"
            );
        }
        assert!(matches!(
            "-----BEGIN OPENSSH PRIVATE KEY-----".parse::<PublicKey>(),
            Err(KeyError::Private)
        ));
    }

    #[test]
    fn a_fingerprint_changes_with_each_file_and_with_the_border_between_them() {
        let all = [
            Fingerprint::of("ab", Some("c")),
            Fingerprint::of("a", Some("bc")),
            Fingerprint::of("ab", Some("")),
            Fingerprint::of("ab", None),
            Fingerprint::of("ab", Some("d")),
        ];
        for (number, one) in all.iter().enumerate() {
            assert_eq!(one.to_string().parse::<Fingerprint>().unwrap(), *one);
            assert!(all.iter().skip(number + 1).all(|other| other != one));
        }
    }
}
