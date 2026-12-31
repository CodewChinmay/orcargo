//! Apps whose code comes from a Git server: the key that the server shows, a new app, and where an app takes its code
//! from. No answer, refusal or log line here holds a token or the private half of a key.

use axum::http::StatusCode;
use serde::{Deserialize, Serialize};

use super::api::{app_refusal, bad, read, session, text, Request};
use super::entries::{given, Answers};
use super::Accounts;
use crate::act;
use crate::apps;
use crate::build;
use crate::config::Stack;
use crate::git::{self, Access, Address, Branch, GitError, Source};
use crate::http::Endpoint;
use crate::lock::LockError;
use crate::machine::Local;
use crate::panel::{refuse, unknown, Refusal};
use crate::secret::Secret;
use crate::stacks::{self, Which};
use crate::store::{AccessError, Number, What};

type Answer = Result<String, Refusal>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Look {
    address: String,
}

/// The key of a server with SSH, for a person to compare; nothing for one with `https`.
#[derive(Serialize)]
struct Looked {
    server: Option<ShownKey>,
}

#[derive(Serialize)]
struct ShownKey {
    kind: String,
    fingerprint: String,
}

/// Where the code is, and what lets the app read it.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Place {
    address: String,
    branch: Option<String>,
    token: Option<String>,
    /// The fingerprint that the person agreed to, for a server with SSH.
    fingerprint: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewApp {
    name: String,
    git: Place,
    entries: Option<Answers>,
}

#[derive(Serialize)]
struct Made {
    number: Number,
    /// The public half of a new key, which has to be added to the repository before anything is fetched.
    key: Option<String>,
}

#[derive(Serialize)]
struct Set {
    key: Option<String>,
}

#[derive(Serialize)]
struct Shown {
    git: Option<Taken>,
}

/// Where an app takes its code from.
#[derive(Serialize)]
struct Taken {
    address: Address,
    branch: Option<Branch>,
    /// The public half of the key of the app.
    key: Option<String>,
    /// Whether it has a token.
    token: bool,
}

pub(super) fn git_refusal(error: &GitError) -> Refusal {
    let status = match error {
        GitError::Address(_)
        | GitError::Branch(_)
        | GitError::Token
        | GitError::NoToken
        | GitError::Silent(_) => StatusCode::BAD_REQUEST,
        GitError::NotAgreed | GitError::Lock(LockError::Busy(_)) => StatusCode::CONFLICT,
        GitError::Container(_) | GitError::Run(_) => StatusCode::SERVICE_UNAVAILABLE,
        // Names files of this machine.
        _ => {
            eprintln!("orcargo: {error}");
            return refuse(
                StatusCode::INTERNAL_SERVER_ERROR,
                "something is wrong on this machine; the log of the panel says what",
            );
        }
    };
    refuse(status, error.to_string())
}

/// An address and a branch that can be used, and what lets the app read there.
struct Ready {
    address: Address,
    branch: Option<Branch>,
    access: Access,
    new_key: bool,
}

impl Ready {
    /// The key that somebody has to add, when it is a new one.
    fn key_to_add(&self, source: &Source) -> Option<String> {
        source.public_key.clone().filter(|_| self.new_key)
    }
}

impl Accounts {
    /// Answers the addresses about Git servers.
    pub(super) fn git(&self, request: &Request<'_>) -> Answer {
        let by = session(request.caller)?;
        // Before the body is read: who may not, or has to give the password, learns nothing.
        match request.endpoint {
            Endpoint::LookAtGit => {
                self.change(|change, now| change.may_create_app(by, now))?;
                let Look { address } = read(request.body)?;
                let address = Address::try_from(address).map_err(|error| git_refusal(&error))?;
                let server = git::server_key(self.messenger.as_ref(), &address)
                    .map_err(|error| git_refusal(&error))?;
                text(&Looked {
                    server: server.map(|server| ShownKey {
                        kind: server.kind,
                        fingerprint: server.fingerprint,
                    }),
                })
            }
            Endpoint::GitApp => {
                self.change(|change, now| change.may_create_app(by, now))?;
                let NewApp { name, git, entries } = read(request.body)?;
                let name = apps::Name::parse(name).map_err(|error| bad(&error))?;
                let entries = given(entries)?;
                let actor = &request.caller.ok_or_else(unknown)?.asker;
                // First, so that a server that does not answer leaves no app behind.
                let ready = self.ready(git, None)?;
                let (version, now) = (self.next_version()?, self.now());
                let machine = Local::new(self.data.clone());
                let app = self
                    .with(|store| {
                        build::make(
                            store,
                            &machine,
                            name,
                            &version,
                            &entries,
                            Some(actor),
                            now,
                            |change| change.may_create_app(by, now),
                        )
                    })
                    .map_err(app_refusal)?;
                let kept = app
                    .stack
                    .as_ref()
                    .ok_or_else(unknown)
                    .and_then(|stack| self.keep(stack, &ready));
                let source = kept.map_err(|why| Refusal {
                    message: format!(
                        "the app is on the list, but where its code is was not kept: {}. Open it and give the address there",
                        why.message
                    ),
                    ..why
                })?;
                text(&Made {
                    number: app.number,
                    key: ready.key_to_add(&source),
                })
            }
            Endpoint::GitOf(number) => {
                let stack = self.app_of_code(number)?;
                let machine = self.messenger.as_ref();
                let git = match Source::of(&stack, machine) {
                    Ok(None) => None,
                    Ok(Some(source)) => Some(Taken {
                        token: source
                            .has_token(&stack, machine)
                            .map_err(|error| git_refusal(&error))?,
                        address: source.address,
                        branch: source.branch,
                        key: source.public_key,
                    }),
                    Err(error) => return Err(git_refusal(&error)),
                };
                text(&Shown { git })
            }
            Endpoint::SetGit(number) => {
                self.change(|change, now| {
                    change.may_edit_app(by, now)?;
                    if change.managed_app(number)? {
                        Ok(())
                    } else {
                        Err(AccessError::NotFound)
                    }
                })?;
                let place: Place = read(request.body)?;
                let stack = self.app_of_code(number)?;
                let ready = self.ready(place, Some(&stack))?;
                let about = format!("{number}: {} {}", stack.name, stack.environment);
                // Asked again: the role or the session can have gone meanwhile. Written down first, so that no change
                // of what is built is missing in the activity.
                self.change(|change, now| {
                    let asker = change.may_edit_app(by, now)?;
                    Ok(change.record(now, Some(&asker), What::GitSet, &about)?)
                })?;
                let source = self.keep(&stack, &ready)?;
                text(&Set {
                    key: ready.key_to_add(&source),
                })
            }
            _ => Err(unknown()),
        }
    }

    /// An app of the panel that Orcargo builds, and that is still there.
    pub(super) fn app_of_code(&self, number: Number) -> Result<Stack, Refusal> {
        let machine = self.messenger.as_ref();
        let stack = self
            .with(|store| {
                if !store.managed_app(number)? {
                    return Ok(None);
                }
                Ok::<_, AccessError>(stacks::find_which(store, Which::Numbered(number)).ok())
            })
            .map_err(|error| super::refusal(&error))?
            .ok_or_else(unknown)?
            .stack
            .ok_or_else(|| {
                refuse(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "the app settings cannot be used",
                )
            })?;
        if act::removed(&stack, machine) {
            return Err(refuse(StatusCode::CONFLICT, "the app was removed"));
        }
        if !build::is_from_code(&stack, machine).is_ok_and(|built| built) {
            return Err(refuse(
                StatusCode::CONFLICT,
                "this app was not made from code, so there is nothing to build",
            ));
        }
        Ok(stack)
    }

    fn ready(&self, place: Place, stack: Option<&Stack>) -> Result<Ready, Refusal> {
        let some = |text: Option<String>| text.filter(|text| !text.is_empty());
        let made = || {
            let address = Address::try_from(place.address)?;
            let branch = some(place.branch).map(Branch::try_from).transpose()?;
            let token = some(place.token).map(|token| Secret::from(token.into_bytes()));
            let agreed = place.fingerprint.as_deref();
            let machine = self.messenger.as_ref();
            let (access, new_key) = Access::agreed(machine, stack, &address, token, agreed)?;
            Ok(Ready {
                address,
                branch,
                access,
                new_key,
            })
        };
        made().map_err(|error: GitError| git_refusal(&error))
    }

    fn keep(&self, stack: &Stack, ready: &Ready) -> Result<Source, Refusal> {
        Source::keep(
            stack,
            self.messenger.as_ref(),
            ready.address.clone(),
            ready.branch.clone(),
            &ready.access,
        )
        .map_err(|error| git_refusal(&error))
    }
}
