//! A drill for a stack with a backup command of its own: a copy of the services that its owner names, and the
//! owner's steps, which put the newest backup back into that copy and look at it.
//!
//! The copy must never reach the data of the stack. So it is built from what is known to be safe, and what is
//! not known is left out or refused, instead of taking a few dangerous settings away.

use std::collections::VecDeque;
use std::time::Duration;

use serde_json::{json, Map, Value};

use super::{DrillError, Place, Project};
use crate::config::{DrillConfig, Stack};
use crate::machine::Machine;
use crate::probe::{self, message_of};
use crate::restore_points::{self, BackupName};
use crate::settings::Settings;
use crate::{compose, version};

/// What a service of the copy keeps. Ports, names, labels, networks and rights over the machine are not here:
/// with them the copy could take the place of the service, be reached, or reach out.
const KEPT: [&str; 23] = [
    "cap_add",
    "cap_drop",
    "command",
    "configs",
    "entrypoint",
    "environment",
    "group_add",
    "healthcheck",
    "image",
    "init",
    "mem_limit",
    "platform",
    "read_only",
    "secrets",
    "security_opt",
    "shm_size",
    "stop_grace_period",
    "stop_signal",
    "sysctls",
    "tmpfs",
    "ulimits",
    "user",
    "working_dir",
];

/// The Compose file of the copy, from what Compose answers about the stack.
///
/// # Errors
/// Why these services cannot be copied without touching what belongs to the stack.
fn copy_of(names: &[String], answer: &str) -> Result<Value, String> {
    let mut project: Value = serde_json::from_str(answer)
        .map_err(|error| format!("cannot read the answer of docker compose config: {error}"))?;
    let mut services = Map::new();
    let mut volumes = Map::new();
    for name in names {
        let service = project
            .get("services")
            .and_then(|services| services.get(name))
            .and_then(Value::as_object)
            .ok_or_else(|| format!("the Compose file has no service `{name}`"))?;
        if service.get("image").and_then(Value::as_str).is_none() {
            return Err(format!(
                "the service `{name}` has no `image`; give the one that is built a name"
            ));
        }
        let mut copy: Map<String, Value> = service
            .iter()
            .filter(|(key, _)| KEPT.contains(&key.as_str()))
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        let mounts = service.get("volumes").and_then(Value::as_array);
        for mount in mounts.into_iter().flatten() {
            if let Some(volume) = own_volume(name, mount)? {
                // Nothing of the definition is taken over: its name or its driver can lead to the real data.
                volumes.insert(volume.to_owned(), json!({}));
            }
        }
        if let Some(mounts) = mounts {
            copy.insert("volumes".to_owned(), json!(mounts));
        }
        services.insert(name.clone(), Value::Object(copy));
    }
    let mut taken = |key: &str| project.get_mut(key).map_or_else(|| json!({}), Value::take);
    Ok(json!({
        "secrets": taken("secrets"),
        "configs": taken("configs"),
        "services": services,
        "volumes": volumes,
        // A database can send its changes elsewhere, such as an archive of its log. The copy must not.
        "networks": {"default": {"internal": true}},
    }))
}

/// The named volume of a mount, which the copy gets anew. Nothing for a mount that cannot change the machine.
fn own_volume<'a>(service: &str, mount: &'a Value) -> Result<Option<&'a str>, String> {
    let text = |key| mount.get(key).and_then(Value::as_str);
    let source = text("source");
    match text("type") {
        Some("volume") => Ok(source),
        Some("tmpfs") => Ok(None),
        Some("bind") => {
            let source = source.unwrap_or("a folder of the machine");
            if source.ends_with("docker.sock") {
                Err(format!("the service `{service}` can give orders to Docker"))
            } else if mount.get("read_only").and_then(Value::as_bool) == Some(true) {
                Ok(None)
            } else {
                Err(format!(
                    "the service `{service}` may write to {source}, which the copy would share with it. Add `:ro` \
                     when it only reads there; data must be in a volume"
                ))
            }
        }
        _ => Err(format!(
            "the service `{service}` has a mount of a kind that Orcargo does not know"
        )),
    }
}

/// A drill that is ready to begin.
pub(super) struct Drill<'a> {
    stack: &'a Stack,
    config: &'a DrillConfig,
    settings: Settings,
    version: String,
    model: Value,
}

impl<'a> Drill<'a> {
    /// Looks whether the services can be copied. This starts nothing.
    pub(super) fn plan(
        stack: &'a Stack,
        machine: &dyn Machine,
        config: &'a DrillConfig,
    ) -> Result<Self, DrillError> {
        let settings = probe::settings(stack, machine).map_err(DrillError::Copy)?;
        let version = match &stack.settings.version_setting {
            Some(setting) => version::current(&settings, setting)
                .map_err(|error| DrillError::Copy(error.to_string()))?
                .to_string(),
            None => String::new(),
        };
        let answer = compose::resolved(stack, machine)
            .map_err(|error| DrillError::Copy(message_of(&settings, &error)))?;
        let model = copy_of(&config.services, &answer).map_err(DrillError::Copy)?;
        Ok(Self {
            stack,
            config,
            settings,
            version,
            model,
        })
    }

    /// Starts the copy and runs the steps in it. The caller removes what was made, however this ends.
    pub(super) fn run(
        mut self,
        machine: &dyn Machine,
        place: &Place,
        show: &mut dyn FnMut(&str),
    ) -> Result<BackupName, DrillError> {
        let backup = restore_points::newest(self.stack, machine, &self.settings)
            .map_err(|error| DrillError::List(error.to_string()))?
            .ok_or(DrillError::NoBackup)?;
        show(&format!("Trying the backup {backup} in a copy."));
        let project = place.name(machine)?;
        if let Some(model) = self.model.as_object_mut() {
            model.insert("name".to_owned(), json!(&project));
        }
        let model = self.model.to_string();
        machine
            .replace(&place.file, &model)
            .map_err(|_| DrillError::State)?;
        let copy = Project {
            machine,
            name: &project,
            model: &model,
        };
        let mut up = vec!["up", "-d", "--no-build", "--wait", "--wait-timeout", "300"];
        up.extend(self.config.services.iter().map(String::as_str));
        copy.compose(&up, Duration::from_mins(15))
            .map_err(|error| DrillError::StartCopy(message_of(&self.settings, &error)))?;
        let file = place.file.to_str().ok_or(DrillError::State)?;
        let variables = [
            // These two make `docker compose` in a step mean the copy, also in a script for the real stack.
            ("COMPOSE_PROJECT_NAME", project.as_str()),
            ("COMPOSE_FILE", file),
            ("COMPOSE_PROFILES", ""),
            ("ORCARGO_DRILL", &project),
            ("ORCARGO_BACKUP", backup.as_str()),
            ("ORCARGO_VERSION", &self.version),
            ("ORCARGO_UPDATE", ""),
            ("ORCARGO_BEFORE", ""),
        ];
        for line in &self.config.steps {
            self.step(machine, line, &variables, show)?;
        }
        Ok(backup)
    }

    fn step(
        &self,
        machine: &dyn Machine,
        line: &str,
        variables: &[(&str, &str)],
        show: &mut dyn FnMut(&str),
    ) -> Result<(), DrillError> {
        let shown = self.settings.hide(line);
        show(&format!("\n> {shown}"));
        let mut last = VecDeque::new();
        let result = machine.step(line, variables, &mut |text| {
            let text = probe::clean(&self.settings, text);
            show(&format!("  {text}"));
            if !text.trim().is_empty() {
                last.push_back(text);
            }
            if last.len() > 3 {
                last.pop_front();
            }
        });
        let said = match result {
            Ok(true) => return Ok(()),
            Ok(false) => message_of(
                &self.settings,
                &last.into_iter().collect::<Vec<_>>().join("\n"),
            ),
            Err(error) => error.to_string(),
        };
        Err(DrillError::Step(format!("`{shown}` failed: {said}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn copy(service: &Value) -> Result<Value, String> {
        let answer = json!({
            "name": "shop",
            "services": {"db": service, "app": {"image": "shop:1"}},
            "networks": {"default": {"name": "shop_default"}},
            "volumes": {"data": {"name": "live", "external": true, "driver_opts": {"device": "/srv/data"}}},
        });
        copy_of(&["db".to_owned()], &answer.to_string())
    }

    #[test]
    fn the_copy_takes_nothing_that_leads_to_the_stack() {
        let copy = copy(&json!({
            "image": "postgres:17",
            "environment": {"POSTGRES_DB": "shop"},
            "container_name": "shop-db",
            "ports": [{"target": 5432, "published": "5432"}],
            "labels": {"traefik.enable": "true"},
            "network_mode": "host",
            "networks": {"default": null},
            "pid": "host",
            "privileged": true,
            "devices": ["/dev/sda"],
            "restart": "always",
            "depends_on": {"app": {"condition": "service_started"}},
            "volumes": [
                {"type": "volume", "source": "data", "target": "/var/lib/postgresql/data"},
                {"type": "bind", "source": "/srv/shop/init.sql", "target": "/init.sql", "read_only": true},
            ],
        }))
        .unwrap();
        let service = &copy["services"]["db"];
        let keys: Vec<_> = service.as_object().unwrap().keys().collect();
        assert_eq!(keys, ["environment", "image", "volumes"]);
        assert_eq!(service["volumes"].as_array().unwrap().len(), 2);
        // The volume has the name of the file only, so it belongs to the project of the copy.
        assert_eq!(copy["volumes"], json!({"data": {}}));
        assert_eq!(copy["networks"], json!({"default": {"internal": true}}));
        assert_eq!(copy["services"].as_object().unwrap().len(), 1);
    }

    #[test]
    fn a_service_that_shares_what_it_writes_is_refused() {
        let with = |mount: Value| copy(&json!({"image": "postgres:17", "volumes": [mount]}));
        let shared = with(json!({"type": "bind", "source": "/srv/data", "target": "/data"}));
        assert!(shared.unwrap_err().contains("/srv/data"));
        let docker = json!({"type": "bind", "source": "/var/run/docker.sock", "target": "/s", "read_only": true});
        assert!(with(docker).unwrap_err().contains("orders to Docker"));
        assert!(with(json!({"type": "cluster", "source": "x", "target": "/x"})).is_err());
        assert!(with(json!({"type": "volume", "target": "/x"})).is_ok());
        assert!(copy(&json!({"build": {"context": "."}}))
            .unwrap_err()
            .contains("has no `image`"));
        let missing = copy_of(&["cache".to_owned()], r#"{"services": {}}"#);
        assert!(missing.unwrap_err().contains("no service `cache`"));
    }
}
