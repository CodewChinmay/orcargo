//! What the Compose file of a release says by itself, read without Docker: which images it names,
//! which variables it reads, and what in it cannot be followed from one file.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Map, Value};

use crate::compose::is_healthcheck;

/// The parts of a Compose file that a review needs.
#[derive(Debug, Default)]
pub(crate) struct Source {
    pub(crate) services: BTreeMap<String, Declared>,
    /// Every variable the file reads.
    pub(crate) variables: BTreeSet<String>,
    /// It takes parts from other files. The server still has the old ones of those.
    pub(crate) other_files: bool,
}

/// One service as the file writes it.
#[derive(Debug, Default)]
pub(crate) struct Declared {
    /// The image, with its variables not filled in.
    pub(crate) image: Option<String>,
    /// The platform it asks for, with its variables not filled in.
    pub(crate) platform: Option<String>,
    /// Why its image cannot be asked at a registry.
    pub(crate) elsewhere: Option<&'static str>,
    /// Its containers say themselves how they are.
    pub(crate) healthcheck: bool,
    profiles: Vec<Value>,
}

impl Source {
    /// Reads a Compose file. Nothing when it is not one.
    pub(crate) fn parse(text: &str) -> Option<Self> {
        let model: Value = serde_saphyr::from_str(text).ok()?;
        let services = model.get("services")?.as_object()?;
        Some(Self {
            services: services
                .iter()
                .map(|(name, service)| (name.clone(), Declared::from(service)))
                .collect(),
            variables: variables(&model),
            other_files: model
                .get("include")
                .is_some_and(|include| !include.is_null())
                || services
                    .values()
                    .any(|service| service.pointer("/extends/file").is_some()),
        })
    }

    /// A Compose file with only the images that a registry can be asked about. Asking for these alone
    /// keeps every other value of the server's settings on the server.
    pub(crate) fn images(&self) -> String {
        let services: Map<String, Value> = self
            .services
            .iter()
            .filter(|(_, service)| service.elsewhere.is_none())
            .filter_map(|(name, service)| {
                let image = service.image.as_ref()?;
                Some((
                    name.clone(),
                    json!({"image": image, "profiles": service.profiles}),
                ))
            })
            .collect();
        json!({ "services": services }).to_string()
    }

    /// Whether a service that runs the version, by the setting that names it, has a check of its own. Nothing
    /// when that cannot be told from this file alone.
    pub(crate) fn checks_the_version(&self, setting: &str) -> Option<bool> {
        let found = self.services.values().any(|service| {
            let image = service.image.as_deref().unwrap_or_default();
            service.healthcheck && names_in(image).contains(setting)
        });
        (found || !self.other_files).then_some(found)
    }

    /// The services that take part when no profile is asked for.
    pub(crate) fn without_profiles(&self) -> BTreeSet<&str> {
        self.services
            .iter()
            .filter(|(_, service)| service.profiles.is_empty())
            .map(|(name, _)| name.as_str())
            .collect()
    }
}

impl Declared {
    fn from(service: &Value) -> Self {
        let has = |name: &str| service.get(name).is_some_and(|value| !value.is_null());
        let text = |name: &str| service.get(name)?.as_str().map(str::to_owned);
        let policy = text("pull_policy");
        let image = text("image");
        let elsewhere = if has("build") {
            Some("it is built on the server, so no registry knows it")
        } else if matches!(policy.as_deref(), Some("never" | "build")) {
            Some("the Compose file says not to fetch it from a registry")
        } else if image.is_none() && has("extends") {
            Some("its image comes from another service with `extends`")
        } else if image.is_none() {
            Some("the Compose file names no image for it")
        } else {
            None
        };
        Self {
            image,
            platform: text("platform"),
            healthcheck: service.get("healthcheck").is_some_and(is_healthcheck),
            elsewhere,
            profiles: service
                .get("profiles")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default(),
        }
    }
}

/// The variables in every text of a Compose model.
pub(crate) fn variables(model: &Value) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    let mut left = vec![model];
    while let Some(value) = left.pop() {
        match value {
            Value::String(text) => names.extend(names_in(text)),
            Value::Array(values) => left.extend(values),
            Value::Object(values) => left.extend(values.values()),
            Value::Null | Value::Bool(_) | Value::Number(_) => {}
        }
    }
    names
}

/// The variables in one text, those in a default value included.
pub(crate) fn names_in(text: &str) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    read(text, &mut |piece| {
        if let Piece::Variable(name, rest) = piece {
            names.insert(name.to_owned());
            names.extend(names_in(rest));
        }
    });
    names
}

/// A text with its variables by their names, never by what they hold. Only `known` is filled in: the
/// version, which is no secret.
pub(crate) fn shown(text: &str, known: Option<(&str, &str)>) -> String {
    let mut shown = String::with_capacity(text.len());
    read(text, &mut |piece| match (piece, known) {
        (Piece::Variable(name, _), Some((wanted, value))) if name == wanted => {
            shown.push_str(value);
        }
        (Piece::Variable(name, _), _) => {
            shown.push_str("${");
            shown.push_str(name);
            shown.push('}');
        }
        (Piece::Text(text), _) => shown.push_str(text),
    });
    shown
}

enum Piece<'a> {
    Text(&'a str),
    /// A name, and what follows it inside its braces.
    Variable(&'a str, &'a str),
}

/// Goes through a text the way Compose reads it: `$$`, `$NAME` and `${NAME...}`.
fn read<'a>(mut text: &'a str, take: &mut dyn FnMut(Piece<'a>)) {
    while let Some((before, after)) = text.split_once('$') {
        take(Piece::Text(before));
        if let Some(rest) = after.strip_prefix('$') {
            take(Piece::Text("$"));
            text = rest;
        } else if let Some((inner, rest)) = after.strip_prefix('{').and_then(braces) {
            let (name, more) = name(inner);
            take(Piece::Variable(name, more));
            text = rest;
        } else {
            let (name, rest) = name(after);
            take(if name.is_empty() {
                Piece::Text("$")
            } else {
                Piece::Variable(name, "")
            });
            text = rest;
        }
    }
    take(Piece::Text(text));
}

fn name(text: &str) -> (&str, &str) {
    let end = text
        .find(|c: char| c != '_' && !c.is_ascii_alphanumeric())
        .unwrap_or(text.len());
    text.split_at(end)
}

/// Splits at the brace that closes the one before this text.
fn braces(text: &str) -> Option<(&str, &str)> {
    let mut open = 1_u32;
    for (at, c) in text.char_indices() {
        match c {
            '{' => open += 1,
            '}' => open -= 1,
            _ => {}
        }
        if open == 0 {
            let (inner, rest) = text.split_at(at);
            return Some((inner, rest.strip_prefix('}')?));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variables_are_read_as_compose_reads_them() {
        let names = names_in("$A-${B:-${C}}/$$D ${E:?say it} cost $5 $");
        assert_eq!(
            names.iter().map(String::as_str).collect::<Vec<_>>(),
            ["5", "A", "B", "C", "E"]
        );
    }

    #[test]
    fn a_name_of_an_image_shows_the_version_and_no_other_value() {
        let shown = |text| shown(text, Some(("V", "1.2.0")));
        assert_eq!(
            shown("ghcr.io/example/shop:${V:?}"),
            "ghcr.io/example/shop:1.2.0"
        );
        assert_eq!(shown("${REG:-private.host}/shop:$V"), "${REG}/shop:1.2.0");
    }

    #[test]
    fn the_file_for_the_images_holds_nothing_else() {
        let source = Source::parse(
            "x-base: &base\n  image: example/shop:${V}\n  environment: {KEY: '${KEY}'}\nservices:\n  \
             app: {<<: *base}\n  tool: {image: busybox, profiles: [t]}\n  own: {build: ., image: own}\n  \
             kept: {image: x, pull_policy: never}\n  more: {extends: {file: o.yaml, service: a}}\n",
        )
        .unwrap();
        assert_eq!(
            source.images(),
            r#"{"services":{"app":{"image":"example/shop:${V}","profiles":[]},"tool":{"image":"busybox","profiles":["t"]}}}"#
        );
        assert!(source.variables.contains("KEY"));
        assert!(source.other_files);
        assert!(!source.without_profiles().contains("tool"));
        for name in ["own", "kept", "more"] {
            assert!(source.services[name].elsewhere.is_some(), "{name}");
        }
    }

    #[test]
    fn only_a_check_of_a_service_with_the_version_says_something_about_it() {
        let app = |check: &str| {
            let text = format!(
                "services:\n  db: {{image: postgres:17, healthcheck: {{test: x}}}}\n  app: {{image: 'shop:${{V}}'{check}}}\n"
            );
            Source::parse(&text).unwrap().checks_the_version("V")
        };
        assert_eq!(app(", healthcheck: {test: [CMD, ok]}"), Some(true));
        assert_eq!(app(", healthcheck: {test: ok}"), Some(true));
        for none in [
            "",
            ", healthcheck: {test: [NONE]}",
            ", healthcheck: {test: NONE}",
            ", healthcheck: {test: ok, disable: true}",
        ] {
            assert_eq!(app(none), Some(false), "{none}");
        }
        let other =
            Source::parse("include: [a.yaml]\nservices: {app: {image: 'shop:${V}'}}").unwrap();
        assert_eq!(other.checks_the_version("V"), None);
    }

    #[test]
    fn what_is_no_compose_file_is_nothing() {
        assert!(Source::parse("one").is_none());
        assert!(Source::parse("services: [").is_none());
    }

    #[test]
    fn a_file_that_takes_parts_from_others_says_so() {
        for (text, others) in [
            ("include: [a.yaml]\nservices: {a: {image: b}}", true),
            ("services: {a: {extends: {file: b.yaml, service: a}}}", true),
            (
                "services: {a: {extends: {service: b}}, b: {image: c}}",
                false,
            ),
        ] {
            assert_eq!(Source::parse(text).unwrap().other_files, others, "{text}");
        }
    }
}
