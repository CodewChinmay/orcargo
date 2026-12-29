//! What uses the disk of this machine: Docker's own totals, and the images that no container uses.
//!
//! It only reads, and it removes nothing. Asking Docker for it makes Docker measure every image and
//! every volume, which is slow on a full machine: one look runs only when somebody asks for it, and
//! [`Kept`] gives the last one to everybody who reads.
//!
//! The sizes of images must not be added up: images share layers, which Docker's own total counts
//! once. So there is no sum here, only Docker's totals and each image by itself.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::compose;
use crate::config::Stack;
use crate::history::History;
use crate::machine::Machine;
use crate::probe::{self, message_of};
use crate::report::fit;
use crate::settings::Settings;
use crate::store::Number;
use crate::text::ProgramText;
use crate::time::utc;
use crate::units::Bytes;

/// The version of the JSON; it changes when a field changes its meaning or goes away.
const FORMAT: u32 = 1;
/// How long Docker has to measure. It walks through every volume, so a full machine takes long.
const SLOW: Duration = Duration::from_mins(2);
/// The list of names costs Docker nothing.
const QUICK: Duration = Duration::from_secs(30);
/// For this many seconds after a look began, asking for another one gives the same answer: a look
/// makes the disk work hard, and nothing it measures changes that fast.
pub(crate) const REST: u64 = 60;

/// One line of the image list, with its tab written as the Docker command line reads it.
const NAMES: &str = r"{{.ID}}\t{{.Repository}}\t{{.Tag}}";
/// Only the images of the long answer: the containers in it have commands and labels, which can
/// hold values of settings, and never get here.
const IMAGES: &str = "{{range .Images}}{{json .}}{{println}}{{end}}";

/// What Docker writes where an image has no name or no tag.
const NONE: &str = "<none>";

/// A stack that may need images, and the way to its files.
#[derive(Clone, Copy)]
pub struct Of<'a> {
    /// Its number in the list.
    pub number: Number,
    /// Its name.
    pub name: &'a str,
    /// Its environment.
    pub environment: &'a str,
    /// Its settings and its machine; nothing when the settings cannot be used.
    pub stack: Option<(&'a Stack, &'a dyn Machine)>,
}

/// The disk that holds Docker's data.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Disk {
    /// Where Docker keeps images and volumes.
    pub folder: String,
    /// The size of the disk, in bytes.
    pub total: u64,
    /// What is free, in bytes.
    pub free: u64,
    /// The used percentage, as `df` rounds it.
    pub used_percent: u8,
}

/// One of Docker's four totals. Each number is absent when Docker's answer did not hold it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Total {
    /// How many there are.
    pub count: Option<u64>,
    /// How many of them are in use.
    pub active: Option<u64>,
    /// What they take, in bytes. Shared layers of images count once.
    pub size: Option<u64>,
    /// What Docker calls reclaimable, in bytes. It is Docker's estimate, not a promise.
    pub reclaimable: Option<u64>,
}

/// Docker's totals. One is absent when Docker's answer had no line for it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Totals {
    /// Images.
    pub images: Option<Total>,
    /// Containers: what they wrote into themselves, without their volumes.
    pub containers: Option<Total>,
    /// Volumes. Orcargo never counts them as something to remove.
    pub volumes: Option<Total>,
    /// What builds left behind to be faster the next time.
    pub build_cache: Option<Total>,
}

/// Why a stack of the list may need an image that no container uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Need {
    /// The last change names its version: going back, or going on, would start it.
    Previous,
    /// The files of the stack name it now, so its next start uses it.
    Current,
}

/// A stack of the list that names the repository of an image.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Holder {
    /// The number of the stack.
    pub number: Number,
    /// Its name.
    pub name: String,
    /// Its environment.
    pub environment: String,
    /// Why it may need this image; nothing for another version of an image of the stack.
    pub need: Option<Need>,
}

/// An image that no container uses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Image {
    /// Docker's identifier of it.
    pub id: ProgramText,
    /// Every name it has, such as `shop:1.3.0`; none for an image without a name.
    pub names: Vec<ProgramText>,
    /// Its size with the layers it shares, in bytes.
    pub size: Option<u64>,
    /// What only this image holds, in bytes: removing it alone frees no more than this. Layers that
    /// two unused images share are in neither, so these do not add up either.
    pub unique: Option<u64>,
    /// The stacks of the list that name its repository. When there is none, Orcargo knows nothing
    /// about it: it may belong to another stack or program of this machine.
    pub stacks: Vec<Holder>,
}

/// A stack of the list whose images could not be learned, so no image is marked for it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NotRead {
    /// The number of the stack.
    pub number: Number,
    /// Its name.
    pub name: String,
    /// Its environment.
    pub environment: String,
}

/// One look at what uses the disk. A part that could not be read is absent and says why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Usage {
    /// The version of this format.
    pub format: u32,
    /// When the look began, in seconds since 1970.
    pub looked: u64,
    /// How many seconds it took.
    pub took: u64,
    /// The disk that holds Docker's data.
    pub disk: Option<Disk>,
    /// Why the disk is not known.
    pub disk_problem: Option<ProgramText>,
    /// Docker's totals.
    pub docker: Option<Totals>,
    /// Why the totals are not known.
    pub docker_problem: Option<ProgramText>,
    /// The images that no container uses, the largest first.
    pub unused_images: Option<Vec<Image>>,
    /// Why the images are not known.
    pub images_problem: Option<ProgramText>,
    /// The stacks whose images could not be learned. While there is one, an image without a stack
    /// may still be needed by it.
    pub stacks_not_read: Vec<NotRead>,
}

/// A number of bytes as Docker writes it, with four digits: `725.6MB`, `12.29kB`, `0B`. Docker counts
/// in thousands. Anything else, such as `N/A`, is not a size.
fn size(text: &str) -> Option<u64> {
    let text = text.trim();
    let end = text.find(|c: char| !(c.is_ascii_digit() || c == '.'))?;
    let (number, unit) = text.split_at(end);
    let factor: u64 = match unit.trim() {
        "B" => 1,
        "kB" => 1_000,
        "MB" => 1_000_000,
        "GB" => 1_000_000_000,
        "TB" => 1_000_000_000_000,
        "PB" => 1_000_000_000_000_000,
        _ => return None,
    };
    let (whole, part) = number.split_once('.').unwrap_or((number, ""));
    let whole = whole.parse::<u64>().ok()?.checked_mul(factor)?;
    if part.is_empty() {
        return Some(whole);
    }
    let scale = 10_u64.checked_pow(u32::try_from(part.len()).ok()?)?;
    let part = part.parse::<u64>().ok()?.checked_mul(factor)? / scale;
    whole.checked_add(part)
}

/// The totals from the short answer of `docker system df`, one JSON object on each line.
fn totals(text: &str) -> Option<Totals> {
    #[derive(Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct Row {
        #[serde(rename = "Type")]
        kind: String,
        #[serde(default)]
        total_count: String,
        #[serde(default)]
        active: String,
        #[serde(default)]
        size: String,
        /// Such as `2.194GB (13%)`.
        #[serde(default)]
        reclaimable: String,
    }
    let mut all = Totals::default();
    let mut any = false;
    for row in text
        .lines()
        .filter_map(|line| serde_json::from_str::<Row>(line).ok())
    {
        let place = match row.kind.as_str() {
            "Images" => &mut all.images,
            "Containers" => &mut all.containers,
            "Local Volumes" => &mut all.volumes,
            "Build Cache" => &mut all.build_cache,
            _ => continue,
        };
        *place = Some(Total {
            count: row.total_count.trim().parse().ok(),
            active: row.active.trim().parse().ok(),
            size: size(&row.size),
            reclaimable: row.reclaimable.split_whitespace().next().and_then(size),
        });
        any = true;
    }
    any.then_some(all)
}

/// The name of an image as Docker lists it: `shop` for `docker.io/library/shop`, and its tag.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Reference {
    repository: String,
    /// Absent for an image that is named by its digest only.
    tag: Option<String>,
}

impl Reference {
    /// Reads what a Compose file names: `shop`, `registry:5000/shop:1.4.0`, `shop@sha256:…`.
    fn parse(text: &str) -> Self {
        let (name, digest) = match text.split_once('@') {
            Some((name, _)) => (name, true),
            None => (text, false),
        };
        let last = name.rfind('/').map_or(0, |slash| slash.saturating_add(1));
        let colon = name
            .get(last..)
            .and_then(|end| end.find(':'))
            .map(|colon| colon.saturating_add(last));
        let (repository, tag) = match colon.and_then(|colon| name.split_at_checked(colon)) {
            Some((repository, tag)) => (repository, Some(tag.trim_start_matches(':'))),
            None => (name, None),
        };
        let tag = match tag {
            Some(tag) => Some(tag.to_owned()),
            None if digest => None,
            None => Some("latest".to_owned()),
        };
        Self {
            repository: familiar(repository),
            tag,
        }
    }

    /// A line of Docker's own list.
    fn listed(repository: &str, tag: &str) -> Option<Self> {
        (repository != NONE).then(|| Self {
            repository: repository.to_owned(),
            tag: (tag != NONE).then(|| tag.to_owned()),
        })
    }

    fn shown(&self) -> String {
        match &self.tag {
            Some(tag) => format!("{}:{tag}", self.repository),
            None => self.repository.clone(),
        }
    }
}

/// A repository without what Docker leaves out when it lists it: Docker Hub, and its `library`.
fn familiar(repository: &str) -> String {
    let (first, rest) = repository.split_once('/').unwrap_or(("", repository));
    let is_registry = first.contains(['.', ':']) || first == "localhost";
    let path = match first {
        "docker.io" | "index.docker.io" => rest,
        _ if is_registry => return repository.to_owned(),
        _ => repository,
    };
    path.strip_prefix("library/").unwrap_or(path).to_owned()
}

/// Whether a tag names this version, alone or with something around it, as `v1.3.0` and
/// `1.3.0-alpine` do: a Compose file may write the version of the stack anywhere in the tag.
fn names_version(tag: &str, version: &str) -> bool {
    let digit = |c: char| c.is_ascii_digit();
    !version.is_empty()
        && tag.match_indices(version).any(|(at, found)| {
            let before = tag.get(..at).unwrap_or_default();
            let after = tag
                .get(at.saturating_add(found.len())..)
                .unwrap_or_default();
            !before.ends_with(digit) && !after.starts_with(digit)
        })
}

/// What one stack may still start.
struct Wants<'a> {
    of: Of<'a>,
    /// The images its files name now.
    images: Vec<Reference>,
    /// The versions of its last change: the one it went from, and the one it went to.
    versions: Vec<String>,
}

impl Wants<'_> {
    /// Nothing when the stack cannot say: its Compose file or its history cannot be read.
    fn of(of: Of<'_>) -> Option<Wants<'_>> {
        let (stack, machine) = of.stack?;
        // The message can hold values of settings, and is not kept.
        let project = compose::project(stack, machine).ok()?;
        let history = History::read(stack, machine).ok()?;
        let images = project
            .services
            .iter()
            .map(|(service, spec)| match &spec.image {
                Some(image) => Reference::parse(image),
                // Compose names what it builds itself after the project and the service.
                None => Reference::parse(&format!("{}-{service}", project.name)),
            })
            .collect();
        let versions = history
            .attempts
            .last()
            .map(|last| vec![last.from.to_string(), last.to.to_string()])
            .unwrap_or_default();
        Some(Wants {
            of,
            images,
            versions,
        })
    }

    /// How this stack stands to an image with these names; nothing when it names none of them.
    fn holds(&self, names: &[Reference]) -> Option<Holder> {
        let mut ours = false;
        let mut need = None;
        for (name, image) in names.iter().flat_map(|name| {
            self.images
                .iter()
                .filter(move |image| image.repository == name.repository)
                .map(move |image| (name, image))
        }) {
            ours = true;
            let found = match (&name.tag, &image.tag) {
                (Some(name), Some(image)) if name == image => Some(Need::Current),
                (Some(name), Some(_)) => self
                    .versions
                    .iter()
                    .any(|version| names_version(name, version))
                    .then_some(Need::Previous),
                // Named by a digest on one side: which image it is cannot be told, so it is kept.
                _ => Some(Need::Current),
            };
            need = need.max(found);
        }
        ours.then(|| Holder {
            number: self.of.number,
            name: self.of.name.to_owned(),
            environment: self.of.environment.to_owned(),
            need,
        })
    }
}

/// An image that no container uses, as Docker describes it.
struct Unused {
    id: String,
    names: Vec<Reference>,
    size: Option<u64>,
    unique: Option<u64>,
}

/// The images that no container uses, from the long answer of `docker system df` and the list of
/// every name. Sorted by size, the largest first; one without a size comes last.
fn unused(measured: &str, listed: &str) -> Result<Vec<Unused>, String> {
    #[derive(Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct Row {
        #[serde(rename = "ID")]
        id: String,
        #[serde(default)]
        repository: String,
        #[serde(default)]
        tag: String,
        #[serde(default)]
        size: String,
        #[serde(default)]
        unique_size: String,
        #[serde(default)]
        containers: String,
    }
    let mut by_id: BTreeMap<&str, Vec<Reference>> = BTreeMap::new();
    for line in listed.lines() {
        let mut parts = line.split('\t');
        if let (Some(id), Some(repository), Some(tag)) = (parts.next(), parts.next(), parts.next())
        {
            by_id
                .entry(id)
                .or_default()
                .extend(Reference::listed(repository, tag));
        }
    }
    let mut all = Vec::new();
    for line in measured.lines().filter(|line| !line.trim().is_empty()) {
        let row: Row = serde_json::from_str(line)
            .map_err(|error| format!("cannot read the answer of docker system df: {error}"))?;
        // Without a count nobody knows whether it is in use, so nothing may be called unused.
        let containers: u64 = row
            .containers
            .trim()
            .parse()
            .map_err(|_| "Docker did not say which images are in use".to_owned())?;
        if containers > 0 {
            continue;
        }
        let mut names = by_id.remove(row.id.as_str()).unwrap_or_default();
        // The long answer shows the first name only; it is all there is for an image that was
        // made between the two questions.
        if names.is_empty() {
            names.extend(Reference::listed(&row.repository, &row.tag));
        }
        all.push(Unused {
            id: row.id,
            names,
            size: size(&row.size),
            unique: size(&row.unique_size),
        });
    }
    all.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.id.cmp(&b.id)));
    Ok(all)
}

/// What a `docker` command wrote, or why it did not, in a few words that are safe to show.
fn docker(machine: &dyn Machine, args: &[&str], limit: Duration) -> Result<String, String> {
    let output = machine
        .run("docker", args, limit)
        .map_err(|error| error.to_string())?;
    if output.success {
        return Ok(output.stdout);
    }
    let message = message_of(&Settings::default(), &output.stderr);
    Err(if message.is_empty() {
        "Docker did not answer".to_owned()
    } else {
        message
    })
}

fn disk(machine: &dyn Machine) -> Result<Disk, String> {
    let folder = probe::engine(machine)
        .map_err(|error| message_of(&Settings::default(), &error))?
        .folder;
    if folder.is_empty() {
        return Err("Docker did not say where it keeps its data".to_owned());
    }
    if !machine.exists(folder.as_ref()) {
        return Err(format!(
            "Docker keeps its data in {folder}, which is not a folder of this machine: Docker runs \
             in a virtual machine or on another one, and its disk is not visible from here"
        ));
    }
    let space = probe::space(machine, &folder)?;
    Ok(Disk {
        folder,
        total: space.total.0,
        free: space.free.0,
        used_percent: space.used,
    })
}

/// Splits what is known from why the rest is not.
fn known<T>(result: Result<T, String>) -> (Option<T>, Option<ProgramText>) {
    match result {
        Ok(value) => (Some(value), None),
        Err(why) => (None, Some(why.into())),
    }
}

/// Looks at what uses the disk. It asks Docker three things at the same time, as Docker measures
/// once for those who ask together, and then the stacks which images they may still start.
///
/// It changes nothing. It can take as long as Docker needs to measure every volume, at most two
/// minutes; what Docker did not say by then is absent, with the reason.
pub fn look(machine: &(dyn Machine + Sync), stacks: &[Of<'_>]) -> Usage {
    let looked = machine.now();
    let (short, long, names) = std::thread::scope(|scope| {
        let broke = |_| Err("the look broke off".to_owned());
        let short =
            scope.spawn(|| docker(machine, &["system", "df", "--format", "{{json .}}"], SLOW));
        let names = scope.spawn(|| {
            let args = ["image", "ls", "--no-trunc", "--format", NAMES];
            docker(machine, &args, QUICK)
        });
        let long = docker(machine, &["system", "df", "-v", "--format", IMAGES], SLOW);
        (
            short.join().unwrap_or_else(broke),
            long,
            names.join().unwrap_or_else(broke),
        )
    });
    let (docker, docker_problem) = known(short.and_then(|text| {
        totals(&text).ok_or_else(|| "cannot read the answer of docker system df".to_owned())
    }));
    let images = long.and_then(|long| unused(&long, &names?));
    // Asked only when there is something to mark.
    let wants: Vec<_> = match &images {
        Ok(images) if !images.is_empty() => {
            stacks.iter().map(|of| Wants::of(*of).ok_or(*of)).collect()
        }
        _ => Vec::new(),
    };
    let stacks_not_read = wants
        .iter()
        .filter_map(|wants| wants.as_ref().err())
        .map(|of| NotRead {
            number: of.number,
            name: of.name.to_owned(),
            environment: of.environment.to_owned(),
        })
        .collect();
    let (unused_images, images_problem) = known(images.map(|images| {
        images
            .into_iter()
            .map(
                |Unused {
                     id,
                     names,
                     size,
                     unique,
                 }| Image {
                    stacks: wants
                        .iter()
                        .filter_map(|wants| wants.as_ref().ok()?.holds(&names))
                        .collect(),
                    id: id.into(),
                    names: names.iter().map(|name| name.shown().into()).collect(),
                    size,
                    unique,
                },
            )
            .collect()
    }));
    let (disk, disk_problem) = known(disk(machine));
    Usage {
        format: FORMAT,
        looked,
        took: machine.now().saturating_sub(looked),
        disk,
        disk_problem,
        docker,
        docker_problem,
        unused_images,
        images_problem,
        stacks_not_read,
    }
}

/// A size for a person; `unknown` when it is not known, never a zero.
fn human(bytes: Option<u64>) -> String {
    match bytes {
        None => "unknown".to_owned(),
        Some(0) => "0".to_owned(),
        Some(bytes) if bytes < 1_000_000 => "under 1 MB".to_owned(),
        Some(bytes) => Bytes(bytes).to_string(),
    }
}

fn count(number: Option<u64>) -> String {
    number.map_or_else(|| "unknown".to_owned(), |number| number.to_string())
}

impl Image {
    /// What a person should know before touching it. It never says that removing is safe.
    fn advice(&self) -> String {
        let named = |need| {
            self.stacks
                .iter()
                .filter(|holder| holder.need == need)
                .map(|holder| format!("{} {}", holder.name, holder.environment))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let (current, previous, other) = (
            named(Some(Need::Current)),
            named(Some(Need::Previous)),
            named(None),
        );
        if !current.is_empty() {
            format!("keep: {current} starts with it")
        } else if !previous.is_empty() {
            format!("keep: the last change of {previous} names this version")
        } else if !other.is_empty() {
            format!("another version of an image of {other}")
        } else {
            "not of a stack in the list".to_owned()
        }
    }
}

impl Usage {
    /// The look as text for a terminal of `width` columns. Names of images stay whole and go on in the
    /// next line, as a person copies them to remove an image.
    #[must_use]
    pub fn terminal_text(&self, width: Option<usize>) -> String {
        let text = self.text();
        match width {
            Some(width) => fit::hang(&text, width),
            None => text,
        }
    }

    /// The look as text for a pipe or a file.
    #[must_use]
    pub fn text(&self) -> String {
        let mut text = String::new();
        // Writing to a string cannot fail.
        let _ = match (&self.disk, &self.disk_problem) {
            (Some(disk), _) => writeln!(
                text,
                "Disk of {}: {}% used, {} free of {}",
                disk.folder,
                disk.used_percent,
                human(Some(disk.free)),
                human(Some(disk.total))
            ),
            (None, why) => writeln!(
                text,
                "Disk: unknown. {}",
                why.as_deref().unwrap_or_default()
            ),
        };
        let took = match self.took {
            0 => "less than a second".to_owned(),
            1 => "1 second".to_owned(),
            seconds => format!("{seconds} seconds"),
        };
        let _ = writeln!(
            text,
            "\nDocker, as it was at {} (measured in {took})",
            utc(self.looked)
        );
        match (&self.docker, &self.docker_problem) {
            (Some(docker), _) => {
                let _ = writeln!(
                    text,
                    "  {:12}{:>8}{:>8}{:>12}  Docker calls reclaimable",
                    "", "count", "in use", "size"
                );
                for (name, total) in [
                    ("images", docker.images),
                    ("containers", docker.containers),
                    ("volumes", docker.volumes),
                    ("build cache", docker.build_cache),
                ] {
                    let _ = match total {
                        Some(total) => writeln!(
                            text,
                            "  {name:12}{:>8}{:>8}{:>12}  {}",
                            count(total.count),
                            count(total.active),
                            human(total.size),
                            human(total.reclaimable)
                        ),
                        None => writeln!(text, "  {name:12} unknown"),
                    };
                }
            }
            (None, why) => {
                let _ = writeln!(text, "  unknown. {}", why.as_deref().unwrap_or_default());
            }
        }
        self.images_text(&mut text);
        for stack in &self.stacks_not_read {
            let _ = writeln!(
                text,
                "The images of {} {} could not be learned, so none is marked for it.",
                stack.name, stack.environment
            );
        }
        text
    }

    /// The part about the images that no container uses.
    fn images_text(&self, text: &mut String) {
        match (&self.unused_images, &self.images_problem) {
            (Some(images), _) if images.is_empty() => {
                text.push_str("\nEvery image is used by a container.\n");
            }
            (Some(images), _) => {
                let _ = writeln!(
                    text,
                    "\nImages that no container uses, the largest first ({}):\n  {:>12}{:>14}  image",
                    images.len(),
                    "size",
                    "only its own"
                );
                for image in images {
                    let names: Vec<&str> = image.names.iter().map(ProgramText::as_str).collect();
                    let name = if names.is_empty() {
                        format!("without a name, {}", short(&image.id))
                    } else {
                        names.join(", ")
                    };
                    let _ = writeln!(
                        text,
                        "  {:>12}{:>14}  {name}\n  {:26}  {}",
                        human(image.size),
                        human(image.unique),
                        "",
                        image.advice()
                    );
                }
                text.push_str(
                    "\nThe sizes do not add up: images share layers. \"Only its own\" is what removing \
                     that one image alone frees.\nOrcargo removes nothing. An image that is not of a \
                     stack in the list may belong to something else on this machine.\n",
                );
            }
            (None, why) => {
                let _ = writeln!(
                    text,
                    "\nImages that no container uses: unknown. {}",
                    why.as_deref().unwrap_or_default()
                );
            }
        }
    }

    /// The look as JSON for a program.
    ///
    /// # Errors
    /// When it cannot be written.
    pub fn json(&self) -> serde_json::Result<String> {
        serde_json::to_string_pretty(self)
    }

    /// Whether Docker said anything at all.
    #[must_use]
    pub fn knows_docker(&self) -> bool {
        self.docker.is_some() || self.unused_images.is_some()
    }
}

/// The start of an identifier, as Docker shortens it.
fn short(id: &str) -> &str {
    let id = id.strip_prefix("sha256:").unwrap_or(id);
    id.get(..12).unwrap_or(id)
}

#[derive(Default)]
struct State {
    /// When the look that runs now began.
    looking: Option<u64>,
    last: Option<Usage>,
}

/// The last look of a panel, for everybody who reads, and whether one runs now.
#[derive(Default)]
pub(crate) struct Kept(Mutex<State>);

/// What the page gets: the last look, how old it is, and whether one runs.
#[derive(Serialize)]
struct Shown<'a> {
    /// Since when a look runs, in seconds since 1970; nothing when none does.
    looking: Option<u64>,
    /// How many seconds a new look has to wait; 0 when asking for one starts it.
    rest: u64,
    /// How old the answer is, in seconds.
    age: Option<u64>,
    /// The last look; nothing when nobody asked since the panel started.
    answer: Option<&'a Usage>,
}

/// Ends the look also when it panics, so the next one can begin.
struct Looking<'a>(&'a Kept);

impl Drop for Looking<'_> {
    fn drop(&mut self) {
        self.0.state().looking = None;
    }
}

impl Kept {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What is known now, as JSON for the one who asks. It asks Docker nothing.
    ///
    /// # Errors
    /// When it cannot be written.
    pub(crate) fn shown(&self, now: u64) -> serde_json::Result<String> {
        let state = self.state();
        let began = state
            .looking
            .or(state.last.as_ref().map(|last| last.looked));
        serde_json::to_string(&Shown {
            looking: state.looking,
            rest: began.map_or(0, |began| REST.saturating_sub(now.saturating_sub(began))),
            age: state
                .last
                .as_ref()
                .map(|last| now.saturating_sub(last.looked)),
            answer: state.last.as_ref(),
        })
    }

    /// Takes a look with `take`, unless one runs now or the last one began less than [`REST`]
    /// seconds ago. It does not wait for a look of somebody else: who reads afterwards gets that one.
    pub(crate) fn look(&self, now: u64, take: impl FnOnce() -> Usage) {
        {
            let mut state = self.state();
            let fresh = state
                .last
                .as_ref()
                .is_some_and(|last| now.saturating_sub(last.looked) < REST);
            if state.looking.is_some() || fresh {
                return;
            }
            state.looking = Some(now);
        }
        let looking = Looking(self);
        let usage = take();
        self.state().last = Some(usage);
        drop(looking);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_sizes_docker_writes_and_nothing_else() {
        assert_eq!(size("0B"), Some(0));
        assert_eq!(size("12.29kB"), Some(12_290));
        assert_eq!(size("725.6MB"), Some(725_600_000));
        assert_eq!(size("16.79GB"), Some(16_790_000_000));
        assert_eq!(size("1.5TB"), Some(1_500_000_000_000));
        for text in [
            "", "N/A", "12", "1e+03MB", "1.2.3GB", "-1MB", "5 apples", ".GB",
        ] {
            assert_eq!(size(text), None, "{text}");
        }
    }

    #[test]
    fn a_total_that_docker_did_not_give_is_absent_and_never_zero() {
        let text = r#"{"Active":"2","Reclaimable":"2.194GB (13%)","Size":"16.79GB","TotalCount":"5","Type":"Images"}
{"Active":"N/A","Reclaimable":"N/A","Size":"1.759GB","TotalCount":"7","Type":"Containers"}
{"Active":"0","Reclaimable":"0B","Size":"0B","TotalCount":"0","Type":"Build Cache"}
{"Type":"Something New","Size":"1GB"}
not json
"#;
        let totals = totals(text).unwrap();
        let images = totals.images.unwrap();
        assert_eq!(
            (images.count, images.active, images.size, images.reclaimable),
            (Some(5), Some(2), Some(16_790_000_000), Some(2_194_000_000))
        );
        let containers = totals.containers.unwrap();
        assert_eq!((containers.active, containers.reclaimable), (None, None));
        assert_eq!(containers.size, Some(1_759_000_000));
        assert_eq!(totals.volumes, None);
        assert_eq!(totals.build_cache.unwrap().size, Some(0));
        assert_eq!(super::totals(""), None);
        assert_eq!(super::totals("Cannot connect to the Docker daemon"), None);
    }

    #[test]
    fn names_an_image_as_docker_lists_it() {
        let parsed = |text| {
            let Reference { repository, tag } = Reference::parse(text);
            (repository, tag.unwrap_or_else(|| "-".to_owned()))
        };
        let is = |text, repository: &str, tag: &str| {
            assert_eq!(
                parsed(text),
                (repository.to_owned(), tag.to_owned()),
                "{text}"
            );
        };
        is("shop", "shop", "latest");
        is("shop:1.4.0", "shop", "1.4.0");
        is("library/shop:1", "shop", "1");
        is("docker.io/library/shop:1", "shop", "1");
        is("docker.io/team/shop", "team/shop", "latest");
        is("registry:5000/shop", "registry:5000/shop", "latest");
        is("registry:5000/shop:1.4.0", "registry:5000/shop", "1.4.0");
        is(
            "registry.example/library/shop:2",
            "registry.example/library/shop",
            "2",
        );
        is("localhost/shop:2", "localhost/shop", "2");
        is("shop@sha256:ab", "shop", "-");
        is("shop:1.4.0@sha256:ab", "shop", "1.4.0");
    }

    fn image(id: &str, name: &str, size: &str, unique: &str, containers: &str) -> String {
        let (repository, tag) = name.split_once(':').unwrap();
        format!(
            r#"{{"ID":"{id}","Repository":"{repository}","Tag":"{tag}","Size":"{size}","SharedSize":"1MB","UniqueSize":"{unique}","Containers":"{containers}"}}"#
        )
    }

    #[test]
    fn lists_what_no_container_uses_by_size_with_every_name() {
        let long = [
            image("a", "shop:1.4.0", "700MB", "10MB", "2"),
            image("b", "shop:1.3.0", "690MB", "5MB", "0"),
            image("c", "<none>:<none>", "N/A", "N/A", "0"),
            image("d", "other:2", "1.2GB", "1.1GB", "0"),
        ]
        .join("\n");
        let names = "b\tshop\t1.3.0\nb\tshop\tstable\nd\tother\t2\nc\t<none>\t<none>\n";
        let all = unused(&long, names).unwrap();
        let ids: Vec<&str> = all.iter().map(|image| image.id.as_str()).collect();
        assert_eq!(ids, ["d", "b", "c"]);
        let shown: Vec<String> = all[1].names.iter().map(Reference::shown).collect();
        assert_eq!(shown, ["shop:1.3.0", "shop:stable"]);
        assert_eq!(
            (all[1].size, all[1].unique),
            (Some(690_000_000), Some(5_000_000))
        );
        // No size is not a size of zero.
        assert_eq!(all[2].names, []);
        assert_eq!((all[2].size, all[2].unique), (None, None));
    }

    #[test]
    fn nothing_is_called_unused_when_docker_does_not_count_the_containers() {
        let long = image("a", "shop:1", "1MB", "1MB", "N/A");
        assert!(unused(&long, "").is_err());
        assert!(unused("not json", "").is_err());
        assert_eq!(unused("", "").unwrap().len(), 0);
    }

    fn wants<'a>(images: &[&str], versions: &[&str]) -> Wants<'a> {
        Wants {
            of: Of {
                number: Number(3),
                name: "shop",
                environment: "production",
                stack: None,
            },
            images: images.iter().map(|image| Reference::parse(image)).collect(),
            versions: versions.iter().map(|&version| version.to_owned()).collect(),
        }
    }

    #[test]
    fn a_version_inside_a_tag_is_kept_for_going_back_too() {
        let stack = wants(&["shop:v1.4.0-alpine"], &["1.3.0", "1.4.0"]);
        let need = |name: &str| {
            let holder = stack.holds(&[Reference::parse(name)]);
            holder.and_then(|holder| holder.need)
        };
        assert_eq!(need("shop:v1.4.0-alpine"), Some(Need::Current));
        assert_eq!(need("shop:v1.3.0-alpine"), Some(Need::Previous));
        assert_eq!(need("shop:1.3.0"), Some(Need::Previous));
        // The same digits inside a longer number are another version.
        for other in ["shop:v11.3.0", "shop:1.3.01", "shop:v1.2.0-alpine"] {
            assert_eq!(need(other), None, "{other}");
        }
    }

    #[test]
    fn marks_what_a_stack_starts_with_and_what_its_last_change_names() {
        let stack = wants(
            &["registry:5000/shop:1.4.0", "db@sha256:ab"],
            &["1.3.0", "1.4.0"],
        );
        let need = |names: &[&str]| {
            let names: Vec<_> = names.iter().map(|name| Reference::parse(name)).collect();
            stack.holds(&names).map(|holder| holder.need)
        };
        assert_eq!(
            need(&["registry:5000/shop:1.4.0"]),
            Some(Some(Need::Current))
        );
        assert_eq!(
            need(&["registry:5000/shop:1.3.0"]),
            Some(Some(Need::Previous))
        );
        assert_eq!(need(&["registry:5000/shop:1.2.0"]), Some(None));
        // One of its names is enough.
        assert_eq!(
            need(&["registry:5000/shop:1.2.0", "registry:5000/shop:1.3.0"]),
            Some(Some(Need::Previous))
        );
        // Named by a digest: any image of that repository may be the one.
        assert_eq!(need(&["db:16"]), Some(Some(Need::Current)));
        // The same name at another registry is another image.
        assert_eq!(need(&["shop:1.4.0"]), None);
        assert_eq!(need(&["other:1.3.0"]), None);
        assert_eq!(need(&[]), None);
    }

    fn usage(looked: u64) -> Usage {
        Usage {
            format: FORMAT,
            looked,
            took: 0,
            disk: None,
            disk_problem: None,
            docker: None,
            docker_problem: None,
            unused_images: None,
            images_problem: None,
            stacks_not_read: Vec::new(),
        }
    }

    #[test]
    fn a_second_look_within_the_rest_gives_the_first_and_a_later_one_looks_again() {
        let kept = Kept::default();
        let shown =
            |now| -> serde_json::Value { serde_json::from_str(&kept.shown(now).unwrap()).unwrap() };
        assert_eq!(
            shown(100),
            serde_json::json!({"looking": null, "rest": 0, "age": null, "answer": null})
        );
        let mut looks = 0;
        for now in [100, 101, 100 + REST - 1] {
            kept.look(now, || {
                looks += 1;
                usage(now)
            });
        }
        assert_eq!(looks, 1);
        let after = shown(130);
        assert_eq!(
            (&after["age"], &after["rest"]),
            (&30.into(), &(REST - 30).into())
        );
        assert_eq!(after["answer"]["looked"], 100);
        kept.look(100 + REST, || {
            looks += 1;
            usage(100 + REST)
        });
        assert_eq!(looks, 2);
        assert_eq!(shown(100 + REST)["answer"]["looked"], 100 + REST);
    }

    #[test]
    fn while_a_look_runs_nobody_starts_another_and_everybody_sees_that_it_runs() {
        let kept = Kept::default();
        kept.look(100, || {
            // Somebody else asks in the middle of it.
            kept.look(101, || unreachable!("a second look at the same time"));
            let during: serde_json::Value =
                serde_json::from_str(&kept.shown(102).unwrap()).unwrap();
            assert_eq!(during["looking"], 100);
            assert_eq!(during["rest"], REST - 2);
            assert!(during["answer"].is_null());
            usage(100)
        });
        let after: serde_json::Value = serde_json::from_str(&kept.shown(103).unwrap()).unwrap();
        assert!(after["looking"].is_null());
        assert_eq!(after["answer"]["looked"], 100);
    }

    #[test]
    fn a_look_that_breaks_off_does_not_stop_the_next_one() {
        let kept = Kept::default();
        let broke = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            kept.look(100, || panic!("planned by the test"));
        }));
        assert!(broke.is_err());
        let mut looked = false;
        kept.look(101, || {
            looked = true;
            usage(101)
        });
        assert!(looked);
    }

    #[test]
    fn the_text_never_calls_an_image_safe_to_remove_and_shows_no_zero_for_unknown() {
        let holder = |need| Holder {
            number: Number(1),
            name: "shop".to_owned(),
            environment: "production".to_owned(),
            need,
        };
        let image = |name: &str, stacks: Vec<Holder>| Image {
            id: "sha256:0123456789abcdef".into(),
            names: if name.is_empty() {
                Vec::new()
            } else {
                vec![name.into()]
            },
            size: Some(700_000_000),
            unique: None,
            stacks,
        };
        let text = Usage {
            disk_problem: Some("no df here".into()),
            docker: Some(Totals {
                images: Some(Total {
                    count: Some(4),
                    active: Some(1),
                    size: Some(16_790_000_000),
                    reclaimable: None,
                }),
                ..Totals::default()
            }),
            unused_images: Some(vec![
                image("shop:1.4.0", vec![holder(Some(Need::Current))]),
                image("shop:1.3.0", vec![holder(Some(Need::Previous))]),
                image("shop:1.2.0", vec![holder(None)]),
                image("", Vec::new()),
            ]),
            ..usage(1_800_000_000)
        }
        .text();
        assert!(text.contains("Disk: unknown. no df here"), "{text}");
        assert!(text.contains("16.7 GB  unknown"), "{text}");
        assert!(text.contains("volumes      unknown"), "{text}");
        assert!(
            text.contains("keep: shop production starts with it"),
            "{text}"
        );
        assert!(
            text.contains("keep: the last change of shop production names this version"),
            "{text}"
        );
        assert!(
            text.contains("another version of an image of shop production"),
            "{text}"
        );
        assert!(text.contains("without a name, 0123456789ab"), "{text}");
        assert!(text.contains("not of a stack in the list"), "{text}");
        assert!(!text.to_lowercase().contains("safe"), "{text}");
        assert!(
            text.contains("        size  only its own  image\n"),
            "{text}"
        );
    }

    #[test]
    fn the_name_of_an_image_stays_whole_in_a_narrow_terminal() {
        let name = format!("registry.example.com/{}:1.0", "shop-".repeat(16));
        let text = Usage {
            unused_images: Some(vec![Image {
                id: "sha256:aa".into(),
                names: vec![name.as_str().into()],
                size: Some(1_000),
                unique: None,
                stacks: Vec::new(),
            }]),
            ..usage(1_800_000_000)
        }
        .terminal_text(Some(80));
        assert!(text.lines().all(|line| line.len() <= 80), "{text}");
        let joined: String = text.split_whitespace().collect();
        assert!(joined.contains(&name), "{text}");
    }

    #[test]
    fn a_look_that_took_no_time_or_one_second_is_said_in_words() {
        let said = |took| {
            Usage {
                took,
                ..usage(1_800_000_000)
            }
            .text()
        };
        assert!(
            said(0).contains("(measured in less than a second)"),
            "{}",
            said(0)
        );
        assert!(said(1).contains("(measured in 1 second)"), "{}", said(1));
        assert!(
            said(17).contains("(measured in 17 seconds)"),
            "{}",
            said(17)
        );
    }
}
