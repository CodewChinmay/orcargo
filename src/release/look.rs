//! One look at the server for a review: the script that only reads there, and what it answered. It needs
//! a shell and Docker, and no Orcargo.

use std::collections::{BTreeMap, BTreeSet};

use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::compose::{digest, repository_digests};
use crate::config::FILE_NAME;
use crate::deploy::{quoted, ALIVE};
use crate::rules::Verdict;
use crate::text::ProgramText;
use crate::version::Version;

const PART: &str = "orcargo-part ";
const CODE: &str = "orcargo-code ";

/// What to look for.
pub(crate) struct Question<'a> {
    /// The folder of the stack on the server, a full path.
    pub(crate) folder: &'a str,
    /// The name of the environment.
    pub(crate) environment: &'a str,
    /// The Compose file and the env file, from that folder.
    pub(crate) compose_file: &'a str,
    pub(crate) env_file: Option<&'a str>,
    /// The setting with the version, when it can be the name of a variable.
    pub(crate) setting: Option<&'a str>,
    pub(crate) version: &'a Version,
    /// Without an env file on the server: the one that will be sent holds the version alone.
    pub(crate) bare: bool,
    /// Only what runs, after a deployment.
    pub(crate) running_only: bool,
}

/// Whether a text can be the name of a variable of a shell.
pub(crate) fn is_name(text: &str) -> bool {
    !text.starts_with(|c: char| c.is_ascii_digit())
        && !text.is_empty()
        && text.chars().all(|c| c == '_' || c.is_ascii_alphanumeric())
}

/// What stands between the two texts that the script reads as its input.
fn mark(question: &Question<'_>) -> String {
    format!("\n#orcargo-images {}\n", question.version)
}

/// The input of the script: the Compose file of the release, and the one with its images only.
pub(crate) fn input(question: &Question<'_>, release: &str, images: &str) -> String {
    format!("{release}{}{images}", mark(question))
}

/// The script. It writes no file and starts nothing.
pub(crate) fn script(question: &Question<'_>) -> String {
    let folder = question.folder.trim_end_matches('/');
    let path = |file: &str| {
        if file.starts_with('/') {
            file.to_owned()
        } else {
            format!("{folder}/{file}")
        }
    };
    let file = path(question.compose_file);
    let project = file.rsplit_once('/').map_or(folder, |(project, _)| project);
    let mut script = format!(
        "docker compose version >/dev/null || exit 1\n\
         docker info >/dev/null || exit 1\n\
         mark={mark}\nproject={project}\nfile={file}\nenv={env}\nsetting={setting}\nversion={version}\nbare={bare}\nwhich={which}\nprogram={program}\nstate={state}\nsettings={settings}\nenvironment={name}\n",
        mark = quoted(&mark(question)),
        project = quoted(project),
        file = quoted(&file),
        env = quoted(&question.env_file.map(path).unwrap_or_default()),
        setting = quoted(question.setting.unwrap_or_default()),
        version = quoted(&question.version.to_string()),
        bare = if question.bare { "yes" } else { "no" },
        which = if question.running_only { "-a" } else { "" },
        program = quoted(&path(".orcargo/orcargo")),
        state = quoted(&path(&format!(".orcargo/{}", question.environment))),
        settings = quoted(&path(FILE_NAME)),
        name = quoted(question.environment),
    );
    script.push_str(BEGIN);
    if !question.running_only {
        script.push_str(ALIVE);
        script.push_str(PLAN);
    }
    script.push_str(RUNNING);
    if !question.running_only {
        script.push_str(REGISTRY);
    }
    // Each part says by itself how it went; one that failed is no failure of the look.
    script.push_str("exit 0\n");
    script
}

/// `run` keeps what a program said in `said`. The new version gets the form that the env file has now,
/// alone or after the name of an image; only the version itself is told.
const BEGIN: &str = r#"all=$(cat)
release=${all%%"$mark"*}
images=${all#*"$mark"}
part() { printf '\norcargo-part %s\n' "$1"; }
run() { said=$("$@" 2>&1 </dev/null); code=$?; printf 'orcargo-code %s\n%s\n' "$code" "$said"; return "$code"; }
compose() {
  if [ -n "$env" ] && [ -f "$env" ]
  then docker compose --project-directory "$project" --env-file "$env" "$@"
  else docker compose --project-directory "$project" "$@"
  fi
}
release() { printf '%s\n' "$release" | compose -f - "$@"; }
images() { printf '%s\n' "$images" | compose -f - "$@"; }
form=missing; active=; value=
if [ -n "$env" ] && [ -f "$env" ] && [ ! -r "$env" ]; then form=unreadable
elif [ -n "$setting" ] && [ -n "$env" ] && [ -f "$env" ]; then
  line=$(sed -n "s/^[[:space:]]*\(export \)\{0,1\}$setting[[:space:]]*=[[:space:]]*//p" "$env" | tail -n 1)
  case $line in
    \"*) line=${line#\"}; line=${line%%\"*} ;;
    \'*) line=${line#\'}; line=${line%%\'*} ;;
    *) line=$(printf '%s' "${line%% #*}" | sed 's/[[:space:]]*$//') ;;
  esac
  name=${line##*/}; before=${line%"$name"}
  case $line in
    '') ;;
    *@*) form=unclear ;;
    *) case $name in
      *:*) form=image; active=${name#*:}; value=$before${name%%:*}:$version ;;
      *) if [ -z "$before" ]; then form=bare; active=$name; value=$version; else form=unclear; fi ;;
    esac ;;
  esac
elif [ "$bare" = yes ]; then form=bare; value=$version
fi
[ -z "$setting" ] || [ -z "$value" ] || export "$setting=$value"
part facts
echo "form $form"
echo "active $active"
if [ -n "$env" ] && [ -f "$env" ]; then echo 'env yes'; fi
if [ -f "$file" ]; then echo 'compose yes'; fi
case ${file##*/} in compose.yaml|compose.yml|docker-compose.yaml|docker-compose.yml)
  for name in compose.override.yaml compose.override.yml docker-compose.override.yaml docker-compose.override.yml; do
    if [ -e "$project/$name" ]; then echo 'override yes'; fi
  done ;;
esac
"#;

/// The option is asked for with `--help`, so nothing runs: a program that does not know it refuses.
const PLAN: &str = r#"rules=
[ -x "$program" ] || program=$(command -v orcargo)
if [ -n "$program" ]; then
  echo 'orcargo yes'
  if "$program" update 1 --expect app=sha256:0000000000000000000000000000000000000000000000000000000000000000 --help >/dev/null 2>&1 </dev/null
  then echo 'expect yes'; fi
  if "$program" update 1 --release 00000000000000000000000000000000 --help >/dev/null 2>&1 </dev/null
  then echo 'whole yes'; fi
  if "$program" hold --help >/dev/null 2>&1 </dev/null; then echo 'rules yes'; rules=yes; fi
fi
if [ -e "$settings" ]; then echo 'settings yes'; else rules=; fi
number=$(cat "$state/deploy/latest" 2>/dev/null)
if [ -n "$number" ] && alive "$state/deploy/$number" "$number"; then echo 'deploy runs'; fi
if [ ! -f "$state/lock" ]; then echo 'lock free'
elif command -v flock >/dev/null; then
  if flock -n -s "$state/lock" true; then echo 'lock free'; else echo 'lock held'; fi
fi
declared='--format json --no-interpolate --no-env-resolution --no-path-resolution'
if [ -n "$rules" ]; then
  part rules; run "$program" hold --for "$version" --file "$settings" --env "$environment" --json
fi
part platform; run docker version --format '{{.Server.Os}}/{{.Server.Arch}}'
part services
run release config --no-env-resolution --services || case $said in
  *'unknown flag'*) part services; run release config --services ;;
esac
part images; run images config --format json
part target; run release --profile '*' config $declared
if [ -f "$file" ]; then part current; run compose -f "$file" --profile '*' config $declared; fi
"#;

const RUNNING: &str = r#"part running
if run release ps $which -q --no-trunc; then
  ids=$(printf '%s\n' "$said" | grep -E '^[0-9a-f]{64}$')
  if [ -n "$ids" ]; then
    part containers
    run docker inspect --format '{{index .Config.Labels "com.docker.compose.service"}}|{{.State.Running}}|{{index .Config.Labels "com.docker.compose.oneoff"}}|{{.Image}}' $ids
    for id in $(printf '%s\n' "$said" | sed -n 's/^.*|\(sha256:[0-9a-f]*\)$/\1/p' | sort -u); do
      part "digests $id"; run docker image inspect --format '{{json .RepoDigests}}' "$id"
    done
  fi
fi
"#;

const REGISTRY: &str = r#"buildx=no
if docker buildx version >/dev/null 2>&1; then buildx=yes; fi
images config --images 2>/dev/null | sort -u | while IFS= read -r image; do
  case $image in ''|-*) continue ;; esac
  if [ "$buildx" = yes ]; then
    part "index $image"
    if run docker buildx imagetools inspect --format '{{json .Manifest}}' "$image"; then
      case $said in *'"manifests"'*) ;; *)
        part "config $image"
        run docker buildx imagetools inspect --format '{{.Image.OS}}/{{.Image.Architecture}}/{{.Image.Variant}}' "$image" ;;
      esac
    fi
  else
    part "manifest $image"; run docker manifest inspect -v "$image"
  fi
done
"#;

/// What the server answered, part by part.
#[derive(Debug, Default)]
pub(crate) struct Look(BTreeMap<String, (bool, String)>);

/// Reads the first JSON value of a text that can hold warnings as well.
fn json<T: DeserializeOwned>(text: &str) -> Option<T> {
    let mut start = 0;
    for line in text.split_inclusive('\n') {
        if line.starts_with(['{', '[']) {
            let text = text.get(start..)?;
            return serde_json::Deserializer::from_str(text)
                .into_iter()
                .next()?
                .ok();
        }
        start += line.len();
    }
    None
}

/// The containers of the services of a stack.
#[derive(Debug, Default)]
pub(crate) struct Running(BTreeMap<String, Vec<Container>>);

#[derive(Debug)]
struct Container {
    runs: bool,
    /// Every digest under which a registry gave its image; nothing when Docker does not know one.
    digests: BTreeSet<String>,
}

/// How what runs of a service compares with a digest.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Same {
    /// Every container has it.
    Yes,
    /// At least one has another.
    No,
    /// Docker does not say.
    Unknown,
    /// There is no container.
    Nothing,
}

impl Running {
    /// Whether anything runs.
    pub(crate) fn any(&self) -> bool {
        self.0.values().flatten().any(|container| container.runs)
    }

    /// The digest a service runs now. An image can have more than one; the asked one comes first.
    pub(crate) fn digest(&self, service: &str, asked: Option<&str>) -> Option<String> {
        let mut found = BTreeSet::new();
        for container in self.of(service).filter(|container| container.runs) {
            let known = asked.filter(|asked| container.digests.contains(*asked));
            let one = match (known, container.digests.len()) {
                (Some(known), _) => known,
                (None, 1) => container.digests.first()?,
                _ => return None,
            };
            found.insert(one.to_owned());
        }
        // Two containers of one service can run two images.
        if found.len() == 1 {
            found.pop_first()
        } else {
            None
        }
    }

    /// Compares a service with the digest it should have. A container that stopped can be an old one,
    /// so it can only confirm.
    pub(crate) fn compare(&self, service: &str, wanted: &str) -> Same {
        let has = |container: &&Container| container.digests.contains(wanted);
        let mut running = self
            .of(service)
            .filter(|container| container.runs)
            .peekable();
        if running.peek().is_none() {
            return match (
                self.of(service).next().is_some(),
                self.of(service).any(|container| has(&container)),
            ) {
                (false, _) => Same::Nothing,
                (true, true) => Same::Yes,
                (true, false) => Same::Unknown,
            };
        }
        running.fold(Same::Yes, |same, container| {
            match (same, has(&container), container.digests.is_empty()) {
                (Same::No, ..) | (_, false, false) => Same::No,
                (Same::Unknown, ..) | (_, false, true) => Same::Unknown,
                (same, true, _) => same,
            }
        })
    }

    fn of(&self, service: &str) -> impl Iterator<Item = &Container> {
        self.0.get(service).into_iter().flatten()
    }
}

/// What the rules in force on a server say about a version.
#[derive(Debug)]
pub(crate) enum Rules {
    /// No settings file is there yet.
    Nothing,
    /// The Orcargo there knows neither rules nor a hold, so none can be in force.
    Older,
    /// There is a settings file and no Orcargo to read it.
    Unknown,
    /// The Orcargo there cannot read them, and would refuse the release.
    Unreadable,
    /// What speaks against the version; empty when nothing does.
    Said(Vec<ProgramText>),
}

/// What a registry gave for a name.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Registry {
    /// It has the image.
    Found {
        digest: Option<String>,
        /// The platforms it is for, as `linux/arm64` or `linux/arm/v7`; empty when it does not say.
        platforms: BTreeSet<String>,
    },
    /// It answered with an error, or could not be asked.
    Said(String),
    /// Nobody asked.
    Nothing,
}

impl Look {
    /// Reads what the script printed.
    pub(crate) fn parse(text: &str) -> Self {
        let mut parts = BTreeMap::new();
        for part in format!("\n{text}").split(&format!("\n{PART}")).skip(1) {
            let (name, rest) = part.split_once('\n').unwrap_or((part, ""));
            let (good, said) = match rest.strip_prefix(CODE) {
                Some(rest) => {
                    let (code, said) = rest.split_once('\n').unwrap_or((rest, ""));
                    (code == "0", said)
                }
                None => (true, rest),
            };
            parts.insert(name.to_owned(), (good, said.trim_end().to_owned()));
        }
        Self(parts)
    }

    /// What a part says when it worked.
    fn good(&self, part: &str) -> Option<&str> {
        self.0
            .get(part)
            .and_then(|(good, said)| good.then_some(said.as_str()))
    }

    /// What a part says when it did not work. It can hold values of settings.
    fn bad(&self, part: &str) -> Option<&str> {
        self.0
            .get(part)
            .and_then(|(good, said)| (!good).then_some(said.as_str()))
    }

    /// Whether the script got to its end.
    pub(crate) fn complete(&self) -> bool {
        self.0.contains_key("running")
    }

    pub(crate) fn fact(&self, name: &str) -> Option<&str> {
        self.good("facts")?
            .lines()
            .find_map(|line| line.strip_prefix(name)?.strip_prefix(' '))
            .filter(|value| !value.is_empty())
    }

    /// What the rules in force on the server say about the version.
    pub(crate) fn rules(&self) -> Rules {
        if self.fact("settings").is_none() {
            return Rules::Nothing;
        }
        if self.fact("orcargo").is_none() {
            return Rules::Unknown;
        }
        if self.fact("rules").is_none() {
            return Rules::Older;
        }
        // Its exit code tells whether something was refused.
        let verdict = self.0.get("rules").and_then(|(_, said)| json(said));
        verdict
            .filter(|verdict: &Verdict| verdict.format == Verdict::FORMAT)
            .map_or(Rules::Unreadable, |verdict| Rules::Said(verdict.refusals))
    }

    pub(crate) fn platform(&self) -> Option<String> {
        let platform = self.good("platform")?.trim();
        let (system, processor) = platform.split_once('/')?;
        let word =
            |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_alphanumeric());
        (word(system) && word(processor)).then(|| platform.to_owned())
    }

    /// The services that take part, as Compose says; warnings between them are no services.
    pub(crate) fn services(&self) -> Option<BTreeSet<&str>> {
        let services: BTreeSet<_> = self.good("services")?.lines().map(str::trim).collect();
        (!services.iter().all(|name| name.is_empty())).then_some(services)
    }

    /// Variables that the server does not have, of those the release reads: the ones it cannot do
    /// without, and the ones that become empty. A warning can name a piece of a value after a `$`, so no
    /// other name goes further.
    pub(crate) fn missing(&self, known: &BTreeSet<String>) -> (BTreeSet<String>, BTreeSet<String>) {
        let said = self.0.get("services").map_or("", |(_, said)| said);
        let names = |before: &str| -> BTreeSet<String> {
            said.split(before)
                .skip(1)
                .map(|rest| {
                    rest.trim_start_matches(['\\', '"'])
                        .chars()
                        .take_while(|c| *c == '_' || c.is_ascii_alphanumeric())
                        .collect::<String>()
                })
                .filter(|name| known.contains(name))
                .collect()
        };
        let needed = if self.bad("services").is_some() {
            names("required variable ")
        } else {
            BTreeSet::new()
        };
        (needed, names("msg=\"The "))
    }

    /// The images by their service, with every variable filled in. They can hold values of settings.
    pub(crate) fn images(&self) -> Option<BTreeMap<String, String>> {
        let model: Value = json(self.good("images")?)?;
        let services = model.get("services")?.as_object()?;
        Some(
            services
                .iter()
                .filter_map(|(name, service)| {
                    Some((name.clone(), service.get("image")?.as_str()?.to_owned()))
                })
                .collect(),
        )
    }

    /// The Compose model of the release (`target`) or of the server now (`current`), or why it is not
    /// known.
    pub(crate) fn model(&self, part: &str) -> Result<&str, &'static str> {
        if let Some(said) = self.good(part) {
            let start = if said.starts_with('{') {
                Some(0)
            } else {
                said.find("\n{")
            };
            if let Some(model) = start.and_then(|start| said.get(start..)) {
                return Ok(model.trim());
            }
        }
        Err(match self.bad(part) {
            Some(said) if said.contains("unknown flag") => {
                "Docker Compose on the server is too old to show the declarations"
            }
            _ if part == "target" => {
                "Docker Compose on the server could not read the Compose file of the release"
            }
            _ => "Docker Compose on the server could not read the Compose file there",
        })
    }

    /// What runs; nothing when Docker did not say.
    pub(crate) fn running(&self) -> Option<Running> {
        self.good("running")?;
        let mut running = Running::default();
        if !self.0.contains_key("containers") {
            return Some(running);
        }
        for line in self.good("containers")?.lines() {
            let mut fields = line.split('|');
            let (Some(service), Some(runs), Some(once), Some(image)) =
                (fields.next(), fields.next(), fields.next(), fields.next())
            else {
                continue;
            };
            if once == "True" {
                continue;
            }
            let digests: Option<Vec<String>> =
                self.good(&format!("digests {image}")).and_then(json);
            running
                .0
                .entry(service.to_owned())
                .or_default()
                .push(Container {
                    runs: runs == "true",
                    digests: repository_digests(&digests.unwrap_or_default()),
                });
        }
        Some(running)
    }

    /// What the registry gave for an image.
    pub(crate) fn registry(&self, image: &str) -> Registry {
        let index = format!("index {image}");
        let manifest = format!("manifest {image}");
        if let Some(said) = self.bad(&index).or_else(|| self.bad(&manifest)) {
            return Registry::Said(said.to_owned());
        }
        if let Some(found) = self.good(&index).and_then(json::<Value>) {
            let mut platforms = platforms(found.get("manifests"), "/platform");
            if platforms.is_empty() {
                let config = self.good(&format!("config {image}"));
                platforms.extend(config.and_then(|text| {
                    let text = text.trim().trim_end_matches('/');
                    (text.contains('/') && !text.contains(['<', ' '])).then(|| text.to_owned())
                }));
            }
            return Registry::Found {
                digest: found.get("digest").and_then(Value::as_str).and_then(digest),
                platforms,
            };
        }
        // The older command gives the parts of an index and not the digest of the index itself.
        if let Some(found) = self.good(&manifest).and_then(json::<Value>) {
            let one = found
                .pointer("/Descriptor/digest")
                .and_then(Value::as_str)
                .and_then(digest);
            let list = if found.is_array() {
                found
            } else {
                Value::Array(vec![found])
            };
            return Registry::Found {
                digest: one,
                platforms: platforms(Some(&list), "/Descriptor/platform"),
            };
        }
        Registry::Nothing
    }
}

fn platforms(manifests: Option<&Value>, place: &str) -> BTreeSet<String> {
    manifests
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|manifest| {
            let platform = manifest.pointer(place)?;
            let word = |name: &str| platform.get(name).and_then(Value::as_str);
            let (system, processor) = (word("os")?, word("architecture")?);
            // Notes about an image, such as how it was built, stand beside the images.
            if system == "unknown" {
                return None;
            }
            Some(match word("variant") {
                Some(variant) => format!("{system}/{processor}/{variant}"),
                None => format!("{system}/{processor}"),
            })
        })
        .collect()
}

/// Whether an image for these platforms runs on this one; nothing when that is not sure.
pub(crate) fn fits(platforms: &BTreeSet<String>, wanted: &str) -> Option<bool> {
    if platforms.is_empty() {
        return None;
    }
    let mut parts = wanted.splitn(3, '/');
    let (system, processor, variant) = (parts.next()?, parts.next()?, parts.next());
    let base = format!("{system}/{processor}");
    // Every 64-bit ARM is v8; for the others the server does not tell its variant.
    let same = |found: &&String| {
        **found == base
            || **found == wanted
            || (processor == "arm64" && **found == format!("{base}/v8"))
    };
    if platforms.iter().any(|found| same(&found)) {
        return Some(true);
    }
    let variants = platforms
        .iter()
        .any(|found| found.starts_with(&format!("{base}/")));
    // These processors can often run the 32-bit programs of their family.
    let family = match processor {
        "amd64" => Some("386"),
        "arm64" => Some("arm"),
        _ => None,
    };
    let related = family.is_some_and(|family| {
        platforms
            .iter()
            .any(|found| found.split('/').nth(1) == Some(family))
    });
    if (variants && variant.is_none()) || related {
        None
    } else {
        Some(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const B: &str = "sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    #[test]
    fn a_platform_fits_only_when_it_is_sure() {
        let fits = |found: &[&str], wanted| {
            fits(&found.iter().map(|one| (*one).to_owned()).collect(), wanted)
        };
        assert_eq!(fits(&[], "linux/amd64"), None);
        assert_eq!(
            fits(&["linux/amd64", "linux/arm64/v8"], "linux/arm64"),
            Some(true)
        );
        assert_eq!(fits(&["linux/amd64"], "linux/arm64"), Some(false));
        assert_eq!(fits(&["linux/386"], "linux/amd64"), None);
        assert_eq!(fits(&["linux/arm/v7"], "linux/arm"), None);
        assert_eq!(fits(&["linux/arm/v7"], "linux/arm/v7"), Some(true));
        assert_eq!(fits(&["windows/amd64"], "linux/amd64"), Some(false));
    }

    #[test]
    fn what_runs_is_compared_with_the_digest_of_the_registry() {
        let look = Look::parse(&format!(
            "\norcargo-part running\norcargo-code 0\nx\n\norcargo-part containers\norcargo-code 0\n\
             app|true|False|{A}\nold|true|False|{B}\nold|true|True|{A}\ndone|false|False|{A}\n\n\
             orcargo-part digests {A}\norcargo-code 0\n[\"example/shop@{A}\",\"example/shop@{B}\"]\n\n\
             orcargo-part digests {B}\norcargo-code 0\nnull\n"
        ));
        let running = look.running().unwrap();
        assert_eq!(running.digest("app", Some(B)).as_deref(), Some(B));
        // Two names and neither was asked for: no guess.
        assert_eq!(running.digest("app", None), None);
        assert_eq!(running.digest("old", Some(A)), None);
        assert_eq!(running.digest("done", Some(A)), None);
        assert_eq!(running.compare("app", A), Same::Yes);
        assert_eq!(running.compare("app", &A.replace('a', "c")), Same::No);
        assert_eq!(running.compare("old", A), Same::Unknown);
        assert_eq!(running.compare("done", A), Same::Yes);
        assert_eq!(running.compare("done", &A.replace('a', "c")), Same::Unknown);
        assert_eq!(running.compare("gone", A), Same::Nothing);
    }

    #[test]
    fn the_older_command_gives_a_digest_for_one_platform_only() {
        let one = format!(
            r#"{{"Descriptor":{{"digest":"{A}","platform":{{"os":"linux","architecture":"arm64"}}}}}}"#
        );
        let look = |json: &str| {
            Look::parse(&format!(
                "orcargo-part manifest x:1\norcargo-code 0\n{json}\n"
            ))
            .registry("x:1")
        };
        let platforms: BTreeSet<_> = ["linux/arm64".to_owned()].into();
        assert_eq!(
            look(&one),
            Registry::Found {
                digest: Some(A.to_owned()),
                platforms: platforms.clone()
            }
        );
        assert_eq!(
            look(&format!("[{one}]")),
            Registry::Found {
                digest: None,
                platforms
            }
        );
    }

    #[test]
    fn a_name_in_a_warning_is_told_only_when_the_release_reads_it() {
        let look = Look::parse(
            "orcargo-part services\norcargo-code 0\ntime=\"x\" level=warning msg=\"The \\\"REG\\\" variable is not set.\"\n\
             time=\"x\" level=warning msg=\"The \\\"horse\\\" variable is not set.\"\napp\n",
        );
        let known = ["REG".to_owned()].into();
        assert_eq!(look.missing(&known).1, known);
        assert!(look.services().unwrap().contains("app"));
    }
}
