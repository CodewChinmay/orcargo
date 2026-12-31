//! The files of an app made from a single image. Docker supplies any registry credentials.

use serde::Deserialize;
use thiserror::Error;

use crate::apps::Draft;
use crate::config::Stack;
use crate::version::Version;

/// The setting in the app's dotenv file that holds the tag, as in the catalogue.
const VERSION: &str = "APP_VERSION";
const START: &str = "docker compose up -d app";
/// Shown in every update, before anything changes: only the image changes, and nothing here knows
/// where the image keeps its data.
const NO_BACKUP: &str = "echo 'Orcargo makes no backup of this app: it does not know where the image keeps its data. Going back starts the earlier image on the data as it is then.'";

#[derive(Deserialize)]
#[serde(try_from = "String")]
pub(crate) struct Reference(String);

#[derive(Debug, Error)]
#[error("give a Docker image reference such as nginx:1.28 or registry.example.com/team/app:1")]
pub(crate) struct InvalidReference;

impl TryFrom<String> for Reference {
    type Error = InvalidReference;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        // The registry can include a port or an IPv6 address. Docker validates the complete
        // reference when it pulls. Keep URLs, credentials and Compose interpolation out here.
        let (name, digest) = text
            .split_once('@')
            .map_or((text.as_str(), None), |(name, digest)| (name, Some(digest)));
        let good_digest = digest.is_none_or(|digest| {
            digest.strip_prefix("sha256:").is_some_and(|hash| {
                hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit())
            })
        });
        if !name.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '[')
            || text.len() > 512
            || name.contains("://")
            || !good_digest
            || !name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"./:_-[]".contains(&byte))
        {
            return Err(InvalidReference);
        }
        Ok(Self(text))
    }
}

impl Reference {
    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }

    /// The repository and the tag, for a reference whose tag an update may change. A reference
    /// without a tag means `latest` to Docker. One with a digest names exactly one image, so it
    /// has no part that an update could change without loosening that pin.
    fn tagged(&self) -> Option<(&str, Version)> {
        if self.0.contains('@') {
            return None;
        }
        // A colon before the last slash belongs to the port of a registry.
        let last = self.0.rfind('/').map_or(0, |slash| slash + 1);
        let Some(colon) = self.0.get(last..)?.find(':') else {
            return Some((&self.0, "latest".parse().ok()?));
        };
        let (repository, tag) = self.0.split_at_checked(last + colon)?;
        Some((repository, tag.strip_prefix(':')?.parse().ok()?))
    }

    /// Whether `update` and `rollback` can change the image of an app made from this reference.
    pub(crate) fn follows_updates(&self) -> bool {
        self.tagged().is_some()
    }

    /// The files of the app. A reference with a tag gets the tag as a setting and the steps of an
    /// update; any other is written as it was given and stays at that image.
    pub(crate) fn draft(&self) -> Draft {
        // JSON quoting is valid YAML and keeps the reference in one scalar.
        let (image, env, settings) = match self.tagged() {
            Some((repository, tag)) => (
                serde_json::json!(format!("{repository}:${{{VERSION}:?}}")),
                format!("{VERSION}={tag}\n"),
                format!(
                    "    version_setting: {VERSION}\n    install: {}\n    update:\n      before_migrate: {}\n      after_migrate: {}\n",
                    serde_json::json!([START]),
                    serde_json::json!([NO_BACKUP, "docker compose pull app"]),
                    serde_json::json!([START]),
                ),
            ),
            None => (serde_json::json!(&self.0), String::new(), String::new()),
        };
        Draft {
            compose: format!(
                "services:\n  app:\n    image: {image}\n    restart: unless-stopped\n    env_file: .env\n"
            ),
            env,
            settings,
        }
    }
}

/// Whether the settings are those of an app that was made from an image whose tag can change.
pub(crate) fn made(stack: &Stack) -> bool {
    let update = stack.settings.update.as_ref();
    update.is_some_and(|update| update.before_migrate.iter().any(|step| step == NO_BACKUP))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_app_of_this_kind_is_known_by_its_settings() {
        let folder = std::env::temp_dir().join(format!("orcargo-image-app-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("orcargo.yaml");
        for (reference, known) in [("nginx:1.28", true), (PINNED, false)] {
            let settings = draft(reference).0.settings;
            let text = format!(
                "version: 1\nname: web\nenvironments:\n  default:\n    compose_file: compose.yaml\n    env_file: .env\n{settings}"
            );
            std::fs::write(&path, text).unwrap();
            assert_eq!(made(&crate::config::load(&path, None).unwrap()), known);
        }
        std::fs::remove_dir_all(&folder).unwrap();
    }

    const PINNED: &str =
        "nginx@sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn draft(text: &str) -> (Draft, bool) {
        let reference = Reference::try_from(text.to_owned()).unwrap();
        (reference.draft(), reference.follows_updates())
    }

    #[test]
    fn a_tag_becomes_the_version_and_a_port_stays_in_the_name() {
        for (given, image, tag) in [
            ("nginx:1.28", "nginx", "1.28"),
            (
                "registry.example.com:5000/team/app:1",
                "registry.example.com:5000/team/app",
                "1",
            ),
            ("[::1]:5000/app:2.0-slim", "[::1]:5000/app", "2.0-slim"),
            // Without a tag Docker takes `latest`; the files say so.
            ("nginx", "nginx", "latest"),
            (
                "registry.example.com:5000/team/app",
                "registry.example.com:5000/team/app",
                "latest",
            ),
        ] {
            let (draft, updates) = draft(given);
            assert!(updates, "{given}");
            let line = format!("    image: \"{image}:${{APP_VERSION:?}}\"\n");
            assert!(draft.compose.contains(&line), "{given}: {}", draft.compose);
            assert_eq!(draft.env, format!("APP_VERSION={tag}\n"), "{given}");
            assert!(draft.settings.contains("version_setting: APP_VERSION"));
        }
    }

    #[test]
    fn a_digest_is_never_loosened() {
        let digest = format!("sha256:{}", "0".repeat(64));
        for name in ["nginx", "nginx:1.28", "registry.example.com:5000/app:1"] {
            let given = format!("{name}@{digest}");
            let (draft, updates) = draft(&given);
            assert!(!updates, "{given}");
            let line = format!("    image: \"{given}\"\n");
            assert!(draft.compose.contains(&line), "{}", draft.compose);
            assert!(draft.env.is_empty() && draft.settings.is_empty(), "{given}");
        }
    }

    #[test]
    fn the_app_starts_again_with_docker() {
        for given in ["nginx:1.28", &format!("nginx@sha256:{}", "0".repeat(64))] {
            assert!(draft(given)
                .0
                .compose
                .contains("    restart: unless-stopped\n"));
        }
    }
}
