//! Built-in app definitions. Each keeps its data on a named Compose volume. The backup service
//! mounts it only when a backup or restore is run.

use std::fmt::Write as _;

use data_encoding::{BASE64URL_NOPAD, HEXLOWER};
use serde::Deserialize;

use crate::apps::Draft;
use crate::secret::{random, SealError};
use crate::settings::REDACT;

pub(crate) const BACKUP: &str = r#"set -eu
umask 077
mkdir -p backups
test "$(docker compose ps -a --services app)" = app
docker compose pull snapshot
if [ -n "${ORCARGO_UPDATE:-}" ]; then
  archive="backups/update-$ORCARGO_UPDATE.tar"
  if [ -s "$archive" ]; then
    printf '%s\n' "$ORCARGO_UPDATE" > backups/latest
    exit
  fi
else
  archive="$(mktemp backups/manual.XXXXXXXX)"
fi
staged="$(mktemp backups/.partial.XXXXXXXX)"
resume=false
if [ -z "${ORCARGO_UPDATE:-}" ] && [ "$(docker compose ps --status running --services app)" = app ]; then
  resume=true
fi
trap 'if "$resume"; then docker compose start app; fi' EXIT
docker compose stop app
docker compose run --rm -T --no-deps snapshot tar -C /data -cf - . > "$staged"
test -s "$staged"
mv "$staged" "$archive"
date +%s > backups/latest
if [ "${ORCARGO_FINAL_BACKUP:-0}" = 1 ]; then
  resume=false
fi
"#;

/// Puts the archive in `$archive` back into the volume of the app, which stays stopped.
const RESTORE: &str = r#"
test -s "$archive"
docker compose pull snapshot
docker compose run --rm -T --no-deps snapshot tar -tf - < "$archive" > /dev/null
docker compose stop app
docker compose run --rm -T --no-deps snapshot sh -ec 'find /data -mindepth 1 -maxdepth 1 -exec rm -rf -- {} +; tar -C /data -xpf -' < "$archive"
"#;

/// The archive that the update made, for `rollback --database restore`.
pub(crate) fn restore_of_update() -> String {
    format!("set -eu\narchive=\"backups/update-${{ORCARGO_UPDATE:?}}.tar\"{RESTORE}")
}

/// Any finished archive, for `restore`. It is not in the settings file, so apps made before `restore` existed
/// have it too.
pub(crate) fn restore_of_backup() -> String {
    format!("set -eu\narchive=\"backups/${{ORCARGO_BACKUP:?}}\"{RESTORE}")
}

pub(crate) const VALKEY_ENTRY: &str = r#"mkdir -p -m 0755 /run/orcargo; umask 077; printf "appendonly yes\nrequirepass %s\n" "$$REDISCLI_AUTH" > /run/orcargo/valkey.conf; chown valkey /run/orcargo/valkey.conf; exec docker-entrypoint.sh valkey-server /run/orcargo/valkey.conf"#;

const VALKEY: &str = r#"
    entrypoint: [sh, -ec, '{entrypoint}']
    healthcheck:
      test: [CMD-SHELL, 'test "$$(valkey-cli --raw ping)" = PONG']
      interval: 5s
"#;

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Recipe {
    Postgresql,
    Mariadb,
    Valkey,
    UptimeKuma,
    Gitea,
}

impl Recipe {
    pub(crate) fn generate(self) -> Result<Draft, SealError> {
        let (image, version, path, series, service, env) = match self {
            Self::Postgresql => (
                "postgres", "17.12-alpine", "/var/lib/postgresql/data", "17.*-alpine|17-alpine",
                r#"    healthcheck:
      test: [CMD-SHELL, 'pg_isready -U "$$POSTGRES_USER" -d "$$POSTGRES_DB"']
      interval: 5s
"#,
                format!("POSTGRES_USER=app\nPOSTGRES_DB=app\n{}", password("POSTGRES_PASSWORD")?),
            ),
            Self::Mariadb => (
                "mariadb", "11.4.14", "/var/lib/mysql", "11.4.*|11.4",
                "    healthcheck:\n      test: [CMD, healthcheck.sh, --connect, --innodb_initialized]\n      interval: 5s\n",
                format!("MARIADB_DATABASE=app\nMARIADB_USER=app\n{}{}",
                    password("MARIADB_PASSWORD")?, password("MARIADB_ROOT_PASSWORD")?),
            ),
            Self::Valkey => (
                "valkey/valkey", "8.0.14-alpine", "/data", "8.0.*-alpine|8.0-alpine",
                VALKEY, password("REDISCLI_AUTH")?,
            ),
            Self::UptimeKuma => (
                "louislam/uptime-kuma", "2-slim", "/app/data", "2.*-slim|2-slim",
                "    expose: [3001]\n", String::new(),
            ),
            Self::Gitea => (
                "gitea/gitea", "1.26.4", "/data", "1.26.*|1.26",
                "    expose: [3000]\n", "GITEA__server__DISABLE_SSH=true\n".into(),
            ),
        };
        let service = service.replace("{entrypoint}", VALKEY_ENTRY);
        let compose = format!(
            "services:\n  app:\n    image: {image}:${{APP_VERSION:?}}\n    restart: unless-stopped\n    env_file: .env\n    volumes: [data:{path}]\n{service}\n  snapshot:\n    image: busybox:1.37\n    profiles: [backup]\n    network_mode: none\n    volumes: [data:/data]\nvolumes:\n  data: {{}}\n"
        );
        let env = format!("APP_VERSION={version}\n{env}");
        Ok(Draft {
            compose,
            env,
            settings: settings(series),
        })
    }
}

fn settings(series: &str) -> String {
    let guard = format!(
        "case \"$ORCARGO_VERSION\" in {series}) ;; *) echo 'this catalogue app needs a version from the same series'; exit 1;; esac"
    );
    let start = "docker compose up -d app";
    let install = serde_json::json!([guard, start]);
    let before = serde_json::json!([guard, "docker compose pull app", BACKUP]);
    let after = serde_json::json!([start]);
    let backup = serde_json::json!(BACKUP);
    let restore = serde_json::json!([restore_of_update()]);
    format!(
        "    version_setting: APP_VERSION\n    install: {install}\n    update:\n      before_migrate: {before}\n      after_migrate: {after}\n    backup:\n      command: {backup}\n      last_backup_command: cat backups/latest\n      max_age: 7d\n    rollback:\n      restore_database: {restore}\n"
    )
}

fn password(name: &str) -> Result<String, SealError> {
    let value = HEXLOWER.encode(&random::<24>()?);
    let mut setting = format!("{name}={value}\n");
    let _: std::fmt::Result = writeln!(
        setting,
        "{REDACT}{}",
        BASE64URL_NOPAD.encode(value.as_bytes())
    );
    Ok(setting)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_app_starts_again_with_docker_and_the_backup_helper_does_not() {
        for recipe in [
            Recipe::Postgresql,
            Recipe::Mariadb,
            Recipe::Valkey,
            Recipe::UptimeKuma,
            Recipe::Gitea,
        ] {
            let compose = recipe.generate().unwrap().compose;
            let read: serde_json::Value = serde_saphyr::from_str(&compose).unwrap();
            let services = &read["services"];
            assert_eq!(services["app"]["restart"], "unless-stopped", "{compose}");
            assert!(services["snapshot"].is_object(), "{compose}");
            assert!(services["snapshot"].get("restart").is_none(), "{compose}");
        }
    }
}
