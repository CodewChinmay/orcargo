//! A read-only inventory of stack declarations that can be compared without keeping dotenv values.

use std::collections::{BTreeMap, BTreeSet};
use std::net::IpAddr;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

use crate::config::Stack;
use crate::image_app::Reference;
use crate::machine::Machine;
use crate::release::source::variables;
use crate::settings::Settings;
use crate::{compose, probe};

const FORMAT: u32 = 1;

/// Why an inventory could not be exported or compared.
#[derive(Debug, Error)]
pub enum Error {
    /// The Compose model could not be obtained.
    #[error("could not read the declared Compose configuration")]
    Compose,
    /// The stack's env file could not be read.
    #[error("could not read the stack's env file")]
    Settings,
    /// The baseline file could not be read.
    #[error("could not read the saved manifest: {0}")]
    Baseline(#[source] std::io::Error),
    /// The document is malformed or has another format version.
    #[error("the saved manifest is not an Orcargo manifest with format {FORMAT}")]
    Format,
}

/// A stack's image, port, mount and variable declarations.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    format: u32,
    services: BTreeMap<String, Service>,
    variables: BTreeSet<String>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Service {
    image: Option<Image>,
    ports: Vec<Declared<Port>>,
    mounts: Vec<Declared<Mount>>,
    variables: BTreeSet<String>,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Image {
    Literal(String),
    InterpolatedTag {
        repository: String,
        variable: String,
    },
    Unresolved,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq, Ord, PartialOrd)]
#[serde(rename_all = "snake_case")]
enum Declared<T> {
    Literal(T),
    Unresolved,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq, Ord, PartialOrd)]
#[serde(deny_unknown_fields)]
struct Port {
    target: u16,
    published: Option<String>,
    binding: Binding,
    protocol: Protocol,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq, Ord, PartialOrd)]
#[serde(rename_all = "snake_case")]
enum Binding {
    AllInterfaces,
    Loopback,
    SpecificAddress,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq, Ord, PartialOrd)]
#[serde(rename_all = "snake_case")]
enum Protocol {
    Tcp,
    Udp,
    Sctp,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq, Ord, PartialOrd)]
#[serde(deny_unknown_fields)]
struct Mount {
    kind: MountKind,
    target: String,
    read_only: bool,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq, Ord, PartialOrd)]
#[serde(rename_all = "snake_case")]
enum MountKind {
    Bind,
    Volume,
    Tmpfs,
    Image,
    Npipe,
    Cluster,
}

#[derive(Deserialize)]
struct Model {
    services: BTreeMap<String, RawService>,
}

#[derive(Deserialize)]
struct RawService {
    image: Option<String>,
    #[serde(default)]
    ports: Vec<Value>,
    #[serde(default, rename = "volumes")]
    mounts: Vec<Value>,
    #[serde(default)]
    #[allow(
        clippy::zero_sized_map_values,
        reason = "Compose returns an object, and IgnoredAny skips its values during deserialization"
    )]
    environment: BTreeMap<String, serde::de::IgnoredAny>,
}

impl Manifest {
    /// Reads the current declared stack without starting Docker containers or opening the store.
    ///
    /// # Errors
    /// When Compose or the stack's env file could not be read.
    pub fn export(stack: &Stack, machine: &dyn Machine) -> Result<Self, Error> {
        let settings = probe::settings(stack, machine).map_err(|_| Error::Settings)?;
        let compose = compose::declarations(stack, machine).map_err(|_| Error::Compose)?;
        Self::from_model(&compose, &settings)
    }

    fn from_model(compose: &str, settings: &Settings) -> Result<Self, Error> {
        let model: Model = serde_json::from_str(compose).map_err(|_| Error::Compose)?;
        Ok(Self {
            format: FORMAT,
            services: model
                .services
                .into_iter()
                .map(|(name, service)| (name, Service::from(service, settings)))
                .collect(),
            variables: settings.names().map(str::to_owned).collect(),
        })
    }

    /// The inventory of a declared Compose model from anywhere. No env file belongs to it, so its variables
    /// are the ones that the model reads.
    pub(crate) fn declared(compose: &str) -> Result<Self, Error> {
        let model: Value = serde_json::from_str(compose).map_err(|_| Error::Compose)?;
        let names: String = variables(&model)
            .into_iter()
            .map(|name| name + "=\n")
            .collect();
        Self::from_model(compose, &Settings::parse(&names))
    }

    /// Reads the exported baseline, using the current manifest format.
    ///
    /// # Errors
    /// When the file could not be read or does not match the supported format.
    pub fn read(path: &Path, machine: &dyn Machine) -> Result<Self, Error> {
        let text = machine.read(path).map_err(Error::Baseline)?;
        let manifest: Self = serde_json::from_str(&text).map_err(|_| Error::Format)?;
        if manifest.format != FORMAT {
            return Err(Error::Format);
        }
        Ok(manifest)
    }

    /// Compares the baseline against this manifest. The result carries field names and keys only.
    #[must_use]
    pub fn plan<'a>(&'a self, baseline: &'a Self) -> Plan<'a> {
        let mut changes = Vec::new();
        let mut unresolved = BTreeMap::new();
        for (name, service) in &self.services {
            let old = baseline.services.get(name);
            let unknown = service.unresolved(old);
            if !unknown.is_empty() {
                unresolved.insert(name.as_str(), unknown);
            }
            if let Some(old) = old {
                let fields = service.changes(old);
                if !fields.is_empty() {
                    changes.push(Change::Changed {
                        service: name,
                        fields,
                    });
                }
            } else {
                changes.push(Change::Added { service: name });
            }
        }
        // An added or removed variable or service can be identified without redisplaying its value.
        for old in baseline.services.keys() {
            if !self.services.contains_key(old) {
                changes.push(Change::Removed { service: old });
            }
        }
        Plan {
            format: FORMAT,
            changes,
            unresolved,
            variables_added: self
                .variables
                .difference(&baseline.variables)
                .map(String::as_str)
                .collect(),
            variables_removed: baseline
                .variables
                .difference(&self.variables)
                .map(String::as_str)
                .collect(),
        }
    }
}

impl Service {
    fn from(raw: RawService, settings: &Settings) -> Self {
        let image = raw.image.map(|image| declared_image(image, settings));
        let mut ports: Vec<_> = raw
            .ports
            .iter()
            .map(|value| declaration(port(value)))
            .collect();
        let mut mounts: Vec<_> = raw
            .mounts
            .iter()
            .map(|value| declaration(mount(value)))
            .collect();
        ports.sort_unstable();
        mounts.sort_unstable();
        Self {
            image,
            ports,
            mounts,
            variables: raw.environment.into_keys().collect(),
        }
    }

    fn changes(&self, old: &Self) -> Vec<Field> {
        [
            (self.image != old.image, Field::Image),
            (self.ports != old.ports, Field::Ports),
            (self.mounts != old.mounts, Field::Mounts),
            (self.variables != old.variables, Field::Variables),
        ]
        .into_iter()
        .filter_map(|(changed, field)| changed.then_some(field))
        .collect()
    }

    fn unresolved(&self, old: Option<&Self>) -> Vec<Field> {
        let both = || std::iter::once(self).chain(old);
        [
            (
                both().any(|one| {
                    matches!(
                        one.image,
                        Some(Image::InterpolatedTag { .. } | Image::Unresolved)
                    )
                }),
                Field::Image,
            ),
            (
                both().any(|one| one.ports.contains(&Declared::Unresolved)),
                Field::Ports,
            ),
            (
                both().any(|one| one.mounts.contains(&Declared::Unresolved)),
                Field::Mounts,
            ),
        ]
        .into_iter()
        .filter_map(|(unknown, field)| unknown.then_some(field))
        .collect()
    }
}

fn declared_image(image: String, settings: &Settings) -> Image {
    let permitted = |name: &str| settings.hide(name) == name;
    if let Some((repository, tag)) = image.split_once(":$") {
        let Some(tag) = tag.strip_prefix('{').and_then(|tag| tag.strip_suffix('}')) else {
            return Image::Unresolved;
        };
        let variable = tag.split([':', '-', '+', '?']).next().unwrap_or("");
        if permitted(repository)
            && Reference::try_from(repository.to_owned()).is_ok()
            && variable.starts_with(|char: char| char == '_' || char.is_ascii_alphabetic())
            && variable
                .bytes()
                .all(|byte| byte == b'_' || byte.is_ascii_alphanumeric())
        {
            return Image::InterpolatedTag {
                repository: repository.to_owned(),
                variable: variable.to_owned(),
            };
        }
        return Image::Unresolved;
    }
    if permitted(&image) && Reference::try_from(image.clone()).is_ok() {
        Image::Literal(image)
    } else {
        Image::Unresolved
    }
}

fn declaration<T>(value: Option<T>) -> Declared<T> {
    value.map_or(Declared::Unresolved, Declared::Literal)
}

fn port(value: &Value) -> Option<Port> {
    let target = u16::try_from(value.get("target")?.as_u64()?).ok()?;
    let published = match value.get("published") {
        Some(value) => {
            let numbers = value.as_str()?;
            let valid = |part: &str| part.parse::<u16>().is_ok();
            if !numbers
                .split_once('-')
                .map_or_else(|| valid(numbers), |(min, max)| valid(min) && valid(max))
            {
                return None;
            }
            Some(numbers.to_owned())
        }
        None => None,
    };
    let binding = match value.get("host_ip") {
        None => Binding::AllInterfaces,
        Some(host) => match host.as_str()?.parse::<IpAddr>().ok()? {
            ip if ip.is_unspecified() => Binding::AllInterfaces,
            ip if ip.is_loopback() => Binding::Loopback,
            _ => Binding::SpecificAddress,
        },
    };
    let protocol = match value
        .get("protocol")
        .and_then(Value::as_str)
        .unwrap_or("tcp")
    {
        "tcp" => Protocol::Tcp,
        "udp" => Protocol::Udp,
        "sctp" => Protocol::Sctp,
        _ => return None,
    };
    Some(Port {
        target,
        published,
        binding,
        protocol,
    })
}

fn mount(value: &Value) -> Option<Mount> {
    let kind = match value.get("type")?.as_str()? {
        "bind" => MountKind::Bind,
        "volume" => MountKind::Volume,
        "tmpfs" => MountKind::Tmpfs,
        "image" => MountKind::Image,
        "npipe" => MountKind::Npipe,
        "cluster" => MountKind::Cluster,
        _ => return None,
    };
    let target = value.get("target")?.as_str()?;
    if target.contains(|char: char| char == '$' || char.is_control()) {
        return None;
    }
    let read_only = value
        .get("read_only")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    Some(Mount {
        kind,
        target: target.to_owned(),
        read_only,
    })
}

/// A read-only comparison of two manifests.
#[derive(Debug, Serialize)]
pub struct Plan<'a> {
    format: u32,
    pub(crate) changes: Vec<Change<'a>>,
    pub(crate) unresolved: BTreeMap<&'a str, Vec<Field>>,
    pub(crate) variables_added: Vec<&'a str>,
    pub(crate) variables_removed: Vec<&'a str>,
}

#[derive(Debug, Serialize)]
#[serde(tag = "change", rename_all = "snake_case")]
pub(crate) enum Change<'a> {
    Added {
        service: &'a str,
    },
    Removed {
        service: &'a str,
    },
    Changed {
        service: &'a str,
        fields: Vec<Field>,
    },
}

/// A part of a service that can differ.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Field {
    /// Its image.
    Image,
    /// The ports it opens.
    Ports,
    /// Its volumes and folders.
    Mounts,
    /// The names of its variables.
    Variables,
}

impl Field {
    pub(crate) const fn word(self) -> &'static str {
        match self {
            Self::Image => "image",
            Self::Ports => "ports",
            Self::Mounts => "mounts",
            Self::Variables => "variables",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn export_and_plan_keep_values_out_and_report_unresolved_fields() {
        let settings = Settings::parse("API_TOKEN=dotenv-marker\nAPP_VERSION=one\n");
        let saved = Manifest::from_model(
            r#"{"services":{"web":{
                "image":"nginx:${APP_VERSION:-default-marker}",
                "environment":{"PASSWORD":"inline-marker"},
                "ports":[{"target":80,"published":"8080","host_ip":"127.0.0.1"}],
                "volumes":[{"type":"bind","source":"/private/source-marker","target":"/data","read_only":true}]
            }}}"#,
            &settings,
        )
        .unwrap();
        let encoded = serde_json::to_string(&saved).unwrap();
        for value in [
            "dotenv-marker",
            "inline-marker",
            "default-marker",
            "source-marker",
        ] {
            assert!(!encoded.contains(value));
        }
        assert!(encoded.contains("API_TOKEN"));
        assert!(encoded.contains("PASSWORD"));
        let baseline = serde_json::from_str(&encoded).unwrap();
        assert_eq!(
            serde_json::to_value(saved.plan(&baseline)).unwrap(),
            json!({"format":1,"changes":[],"unresolved":{"web":["image"]},
                   "variables_added":[],"variables_removed":[]}),
        );
        let current = Manifest::from_model(
            r#"{"services":{"web":{"image":"nginx:stable","ports":[{"target":80,"published":"8081"}]}}}"#,
            &Settings::parse("NEW=never-shown\n"),
        )
        .unwrap();
        assert_eq!(
            serde_json::to_value(current.plan(&baseline)).unwrap(),
            json!({"format":1,"changes":[{"change":"changed","service":"web",
                  "fields":["image","ports","mounts","variables"]}],"unresolved":{"web":["image"]},
                  "variables_added":["NEW"],"variables_removed":["API_TOKEN","APP_VERSION"]}),
        );
    }
}
