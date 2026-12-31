//! Signing in and what follows, the start of the panel, the activity, and a flood of strangers.

use std::io::{Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Barrier};
use std::time::Duration;

use serde_json::{json, Value};

use super::{send, Folder, Member, Pretend, World, OTHER, PASSWORD, T};
use crate::accounts::Accounts;
use crate::asker::Asker;
use crate::asker::Role::{Admin, Operator, Viewer};
use crate::job::{Jobs, Origin};
use crate::panel::Panel;
use crate::people::Gate;
use crate::stacks::{Listed, State};
use crate::store::Number;
use crate::{serve, store};

const WRONG: &str = "not the password at all";

/// A sign-in as it is sent.
fn sign_in(world: &World, body: &Value) -> super::Reply {
    world.send("POST", "session", None, &body.to_string())
}

fn status(world: &World, who: &Member) -> u16 {
    world.send("GET", "me", Some(&who.token), "").status
}

#[test]
fn a_sign_in_with_and_without_a_code_and_a_sign_out() {
    let world = World::empty();
    let hello = |world: &World| world.send("GET", "hello", None, "").json();
    assert_eq!(hello(&world), json!({ "mode": "people", "setup": true }));
    let ann = world.owner("ann");
    assert_eq!(hello(&world), json!({ "mode": "people", "setup": false }));
    let ask = json!({ "name": "Ann", "password": PASSWORD });
    let signed = sign_in(&world, &ask);
    assert_eq!(signed.status, 200, "{}", signed.body);
    let again = world.member(signed.json()["token"].as_str().unwrap());
    let secret = world.authenticator(&ann);
    // Setting it up ended the other session.
    assert_eq!(status(&world, &again), 401);
    let needs = sign_in(&world, &ask);
    assert_eq!(needs.json(), json!({ "needs": "code" }));
    // Only a later step counts than the one that set it up.
    world.pass(30);
    let device = signed.json()["device"].clone();
    let code = world.code(&secret);
    let ask = json!({ "name": "ann", "password": PASSWORD, "code": code, "device": device });
    let signed = sign_in(&world, &ask);
    assert_eq!(signed.status, 200, "{}", signed.body);
    let used = sign_in(&world, &ask);
    assert_eq!(used.status, 401, "a code counts once");
    let other = world.member(signed.json()["token"].as_str().unwrap());
    world.ok("DELETE", "session", &other, &Value::Null);
    assert_eq!(status(&world, &other), 401);
    assert_eq!(status(&world, &ann), 200);
}

#[test]
fn wrong_passwords_wait_and_retry_after_says_how_long() {
    let world = World::empty();
    world.owner("ann");
    // A name that nobody has waits in the same way.
    for name in ["ann", "nobody"] {
        let wrong = json!({ "name": name, "password": WRONG });
        for _ in 0..5 {
            assert_eq!(sign_in(&world, &wrong).status, 401);
        }
        for wait in [1, 2, 4] {
            let early = sign_in(&world, &wrong);
            assert_eq!((early.status, early.retry_after()), (429, Some(wait)));
            world.pass(wait - 1);
            assert_eq!(sign_in(&world, &wrong).retry_after(), Some(1));
            world.pass(1);
            assert_eq!(sign_in(&world, &wrong).status, 401, "it was true");
        }
    }
}

#[test]
fn a_change_of_the_password_ends_the_other_sessions() {
    let world = World::empty();
    let ann = world.owner("ann");
    let signed = sign_in(&world, &json!({ "name": "ann", "password": PASSWORD }));
    let other = world.member(signed.json()["token"].as_str().unwrap());
    let body = json!({ "old": WRONG, "new": OTHER }).to_string();
    let wrong = world.send("POST", "me/password", Some(&ann.token), &body);
    assert_eq!(wrong.status, 403, "who is signed in keeps the session");
    let (key, _) = world.key(&ann, Viewer);
    let body = json!({ "old": PASSWORD, "new": OTHER });
    let changed = world.ok("POST", "me/password", &ann, &body);
    assert_eq!(changed["keys"].as_array().unwrap().len(), 1);
    assert_eq!(status(&world, &other), 401);
    assert_eq!(status(&world, &ann), 200);
    let stacks = world.send("GET", "stacks", Some(&key), "");
    assert_eq!(stacks.status, 200);
    let old = sign_in(&world, &json!({ "name": "ann", "password": PASSWORD }));
    assert_eq!(old.status, 401);
}

#[test]
fn the_setup_link_used_twice_at_the_same_moment_makes_one_owner() {
    let world = World::empty();
    let link = world.accounts.first_link(None).unwrap().unwrap();
    let (_, code) = link.expose().split_once("#setup=").unwrap();
    let barrier = Barrier::new(2);
    let port = world.server.port;
    let statuses: Vec<u16> = std::thread::scope(|scope| {
        let threads: Vec<_> = ["ann", "bob"]
            .map(|name| {
                let barrier = &barrier;
                scope.spawn(move || {
                    let body = json!({ "code": code, "name": name, "password": PASSWORD });
                    barrier.wait();
                    send(port, "POST", "setup", None, &body.to_string()).status
                })
            })
            .into_iter()
            .collect();
        threads.into_iter().map(|t| t.join().unwrap()).collect()
    });
    let mut sorted = statuses.clone();
    sorted.sort_unstable();
    assert_eq!(sorted, [200, 410], "{statuses:?}");
    assert!(world.accounts.first_link(None).unwrap().is_none());
}

#[test]
fn an_owner_without_an_authenticator_cannot_require_one() {
    let world = World::empty();
    let ann = world.owner("ann");
    let bob = world.add(&ann, "bob", Operator);
    world.key(&bob, Viewer);
    let body = json!({ "authenticator_required": true });
    let refused = world.send("PATCH", "settings", Some(&ann.token), &body.to_string());
    assert_eq!(refused.status, 409);
    assert!(refused.body.contains("of your own"), "{}", refused.body);
    world.authenticator(&ann);
    assert_eq!(
        world.ok("GET", "settings", &ann, &Value::Null),
        json!({ "authenticator_required": false, "would_stop": { "people": 1, "keys": 1 } })
    );
    assert_eq!(
        world.ok("PATCH", "settings", &ann, &body),
        json!({ "stopped": { "people": 1, "keys": 1 } })
    );
}

fn says_hello(port: u16) -> bool {
    let Ok(mut stream) = TcpStream::connect(("127.0.0.1", port)) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_millis(100)));
    let mut answer = String::new();
    write!(
        stream,
        "GET /api/v1/hello HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"
    )
    .is_ok()
        && stream.read_to_string(&mut answer).is_ok()
        && answer.starts_with("HTTP/1.1 200 ")
}

/// The whole `serve`, on a new socket over the data folder of the world. It goes on until the tests
/// end.
fn serve_again(world: &World, port: serve::Port) -> Result<u16, String> {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let number = listener.local_addr().unwrap().port();
    let data = world.folder.data();
    let accounts = Arc::new(Accounts::with_gate(&data, number, Gate::cheap(), || T).unwrap());
    let options = serve::Options {
        addresses: None,
        gateway: None,
        data,
        reread: Duration::from_secs(1),
        launch: Box::new(|_, _, _, _| unreachable!()),
        port,
        stopping: Box::new(|| {}),
        accounts: Some(accounts.clone()),
        apps_every: serve::APPS_EVERY,
    };
    let (ended, end) = mpsc::channel();
    std::thread::spawn(move || {
        let done = serve::run(listener, accounts, options, |_| super::Pretend::default());
        drop(ended.send(done.map_err(|error| error.to_string())));
    });
    // A start that fails ends at once; one that serves answers, and does not end.
    for _ in 0..100 {
        if let Ok(done) = end.recv_timeout(Duration::from_millis(20)) {
            return Err(done.expect_err("the panel ended by itself"));
        }
        if says_hello(number) {
            return Ok(number);
        }
    }
    panic!("the panel neither served nor ended");
}

#[test]
fn a_panel_that_opened_its_own_port_ends_every_session_before_it_answers() {
    let world = World::empty();
    let ann = world.owner("ann");
    let asked = |port| send(port, "GET", "me", Some(&ann.token), "").status;
    let held = serve_again(&world, serve::Port::System).unwrap();
    assert_eq!(asked(held), 200);
    let own = serve_again(&world, serve::Port::Own).unwrap();
    assert_eq!(asked(own), 401);
}

#[test]
fn a_panel_that_cannot_end_the_sessions_does_not_start() {
    let world = World::empty();
    let ann = world.owner("ann");
    let database = rusqlite::Connection::open(world.folder.data().join(store::DATABASE)).unwrap();
    database
        .execute_batch(
            "CREATE TRIGGER kept BEFORE DELETE ON sessions BEGIN SELECT RAISE(ABORT, 'no'); END;",
        )
        .unwrap();
    serve_again(&world, serve::Port::Own).unwrap_err();
    // The system held the port: nothing has to be ended, so it serves.
    let held = serve_again(&world, serve::Port::System).unwrap();
    assert_eq!(send(held, "GET", "me", Some(&ann.token), "").status, 200);
}

#[test]
fn what_was_being_tried_when_the_panel_ended_is_over_at_the_next_start() {
    let world = World::empty();
    let ann = world.owner("ann");
    let database = rusqlite::Connection::open(world.folder.data().join(store::DATABASE)).unwrap();
    // As a panel leaves it that is ended while it checks passwords.
    database
        .execute_batch("UPDATE sessions SET trying = 5")
        .unwrap();
    let body = json!({ "password": PASSWORD }).to_string();
    let confirm = |port| send(port, "POST", "me/confirm", Some(&ann.token), &body).status;
    assert_eq!(confirm(world.server.port), 503);
    let next = serve_again(&world, serve::Port::System).unwrap();
    assert_eq!(confirm(next), 200);
}

#[test]
fn accounts_whose_secrets_cannot_be_opened_do_not_open() {
    let folder = Folder::new();
    let data = folder.data();
    drop(Accounts::open(&data, 1, || T).unwrap());
    std::fs::remove_file(data.join("secret.key")).unwrap();
    let error = Accounts::open(&data, 1, || T).err().unwrap().to_string();
    assert!(error.contains("is gone"), "{error}");
}

#[test]
fn the_activity_names_who_did_it_in_pages_and_hides_from_a_viewer() {
    let world = World::empty();
    let ann = world.owner("ann");
    let vic = world.add(&ann, "vic", Viewer);
    let opal = world.add(&ann, "opal", Operator);
    let (key, key_number) = world.key(&opal, Operator);
    // A change of the key is written down with the key and its person.
    let act = json!({ "do": "start_all" }).to_string();
    let begun = world.send("POST", "stacks/0/act", Some(&key), &act);
    assert_eq!(begun.status, 200, "{}", begun.body);
    let jobs = Jobs::of(&world.folder.stack());
    let by = jobs.read(1).unwrap().by.unwrap();
    assert_eq!(
        by,
        Asker::Key {
            id: key_number,
            name: "ci".to_owned(),
            person_id: opal.id,
            person: "opal".to_owned()
        }
    );
    // What a program said, which a viewer does not get.
    std::fs::write(
        world.folder.0.join(".orcargo/dev/history.jsonl"),
        format!(
            "{}\n{}\n",
            r#"{"event":"started","time":100,"kind":"update","from":"1.0","to":"1.1","first":100,"before":null}"#,
            r#"{"event":"finished","time":101,"ending":"failed","message":"MARKER"}"#
        ),
    )
    .unwrap();
    let entries = |who: &str, query: &str| {
        let reply = world.send("GET", &format!("activity{query}"), Some(who), "");
        assert_eq!(reply.status, 200, "{}", reply.body);
        reply
    };
    let all = entries(&ann.token, "");
    assert!(all.body.contains("MARKER"));
    assert!(all.body.contains(r#""what":"invited""#), "{}", all.body);
    for who in [&vic.token, &key] {
        let seen = entries(who, "").body;
        assert!(!seen.contains(r#""source":"panel""#), "{seen}");
        assert!(seen.contains(r#""source":"job""#), "{seen}");
        assert_eq!(seen.contains("MARKER"), who == &key, "{seen}");
    }
    // Sixty more, and the pages hold them all once, newest first.
    for _ in 0..60 {
        world.pass(1);
        drop(
            jobs.begin("Stop everything", world.now(), None, Origin::Panel)
                .unwrap(),
        );
    }
    let first = entries(&vic.token, "").json();
    assert_eq!(first["entries"].as_array().unwrap().len(), 50);
    let next = first["next"].as_str().unwrap();
    let second = entries(&vic.token, &format!("?before={next}")).json();
    assert_eq!(second["next"], Value::Null);
    let times: Vec<u64> = first["entries"]
        .as_array()
        .unwrap()
        .iter()
        .chain(second["entries"].as_array().unwrap())
        .map(|entry| entry["at"].as_u64().unwrap())
        .collect();
    // The version of the history, and the fifty changes of the page that are kept.
    assert_eq!(times.len(), 51);
    assert!(times.is_sorted_by(|a, b| a >= b), "{times:?}");
    let bad = world.send("GET", "activity?before=x", Some(&vic.token), "");
    assert_eq!(bad.status, 400);
}

#[test]
fn a_stack_is_taken_off_and_is_gone_from_the_page() {
    let world = World::empty();
    let ann = world.owner("ann");
    let number = world.listed_stack();
    let path = format!("stacks/{number}");
    world.ok("DELETE", &path, &ann, &Value::Null);
    let again = world.send("DELETE", &path, Some(&ann.token), "");
    assert_eq!(again.status, 404);
}

#[test]
fn what_is_sent_is_not_repeated_in_a_refusal() {
    let world = World::empty();
    let ann = world.owner("ann");
    for body in [
        r#"{"name":"ann","password":"SECRETWORD12","more":1}"#,
        r#"{"name":"ann","password":["SECRETWORD12"]}"#,
        r#""SECRETWORD12""#,
        r#"{"name":"ann""#,
    ] {
        for path in ["session", "setup", "link", "me/password", "me/confirm"] {
            let reply = world.send("POST", path, Some(&ann.token), body);
            assert_eq!(reply.status, 400, "{path} {body}");
            assert!(!reply.body.contains("SECRET"), "{}", reply.body);
        }
    }
}

struct End<'a>(&'a AtomicBool);

impl Drop for End<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// Strangers try passwords at the real cost and open connections that say nothing, and who is signed
/// in is still served, also for what computes a password.
#[test]
fn a_flood_of_strangers_leaves_who_is_signed_in_served() {
    let world = World::with_gate(Gate::default());
    let ann = world.owner("ann");
    let bob = world.add(&ann, "bob", Admin);
    let port = world.server.port;
    let over = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let over = &over;
        let flood: Vec<_> = (0..48)
            .map(|number| {
                scope.spawn(move || {
                    let mut turned_away = 0;
                    while !over.load(Ordering::SeqCst) {
                        let Ok(mut stream) = TcpStream::connect(("127.0.0.1", port)) else {
                            continue;
                        };
                        // Half of them only open a connection.
                        if number % 2 == 0 {
                            let body = json!({ "name": "ann", "password": WRONG }).to_string();
                            drop(write!(
                                stream,
                                "POST /api/v1/session HTTP/1.1\r\nHost: 127.0.0.1\r\n\
                                 Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                                body.len()
                            ));
                        }
                        let mut answer = String::new();
                        drop(stream.read_to_string(&mut answer));
                        turned_away += u32::from(answer.starts_with("HTTP/1.1 503 "));
                    }
                    turned_away
                })
            })
            .collect();
        // Ends the flood also when an assertion below fails, or the test would never end.
        let _end = End(over);
        std::thread::sleep(Duration::from_millis(500));
        let body = json!({ "password": PASSWORD }).to_string();
        for _ in 0..20 {
            assert_eq!(status(&world, &ann), 200);
            assert_eq!(status(&world, &bob), 200);
        }
        for who in [&ann, &bob] {
            let confirmed = world.send("POST", "me/confirm", Some(&who.token), &body);
            assert_eq!(confirmed.status, 200, "{}", confirmed.body);
        }
        over.store(true, Ordering::SeqCst);
        // Waiting connections end by themselves after five seconds.
        let turned_away: u32 = flood.into_iter().map(|t| t.join().unwrap()).sum();
        assert!(turned_away > 0, "the flood reached the limit");
    });
}

#[test]
fn a_link_of_the_terminal_that_still_works_is_told_to_its_person() {
    let world = World::empty();
    let ann = world.owner("ann");
    let bob = world.add(&ann, "bob", Admin);
    let name = crate::people::Name::parse("bob").unwrap();
    let now = crate::people::Moment(world.now());
    world
        .accounts
        .with(|store| store.change(|change| change.reset_link(None, &name, now).map(drop)))
        .unwrap();
    // The reset ended their access; a link of the page lets them in, and leaves the other.
    let path = format!("people/{}/link", bob.id);
    let link = world.ok("POST", &path, &ann, &Value::Null);
    let body = json!({ "code": link["code"], "password": OTHER }).to_string();
    let reply = world.send("POST", "link", None, &body);
    let again = world.member(reply.json()["token"].as_str().unwrap());
    let me = world.ok("GET", "me", &again, &Value::Null);
    assert_eq!(me["terminal_link_until"], world.now() + 30 * 60);
}

#[test]
fn an_address_is_added_looked_at_and_removed_and_written_down_with_who_did_it() {
    let world = World::empty();
    let owner = world.owner("ann");
    let stack = world.stack_with_addresses();
    let ask = |method: &str, path: &str, body: &Value| {
        let body = if body.is_null() {
            String::new()
        } else {
            body.to_string()
        };
        world.send(method, path, Some(&owner.token), &body)
    };
    let new = |name: &str, service: &str| json!({ "stack": stack, "name": name, "service": service, "port": 8080 });

    let services = world.ok("GET", "stacks/0/services", &owner, &Value::Null);
    assert_eq!(
        services,
        json!([{ "name": "web", "ports": [8080, 9000], "on_host": false }])
    );

    let added = world.ok("POST", "addresses", &owner, &new("Shop.LocalHost", "web"));
    assert!(
        added["next"].as_str().unwrap().contains("no gateway"),
        "{added}"
    );
    for (body, status, part) in [
        (new("shop.localhost", "web"), 409, "added already"),
        (new("other.localhost", "db"), 409, "has no service `db`"),
        (new("shop", "web"), 400, "has no dot"),
        (
            json!({ "stack": stack }),
            400,
            "not what this address takes",
        ),
        (
            json!({ "stack": 99, "name": "x.localhost", "service": "web", "port": 1 }),
            404,
            "99",
        ),
    ] {
        let reply = ask("POST", "addresses", &body);
        assert_eq!(reply.status, status, "{body}: {}", reply.body);
        assert!(reply.body.contains(part), "{body}: {}", reply.body);
    }

    let seen = world.ok("GET", "addresses", &owner, &Value::Null);
    assert_eq!(seen["gateway"]["state"], "not_installed");
    let one = &seen["addresses"][0];
    assert_eq!(one["name"], "shop.localhost");
    assert_eq!(one["from"], "added");
    assert_eq!(one["id"], added["id"]);

    for path in ["addresses/999", "addresses/999/look"] {
        let method = if path.ends_with("look") {
            "POST"
        } else {
            "DELETE"
        };
        assert_eq!(ask(method, path, &Value::Null).status, 404, "{path}");
    }
    let path = format!("addresses/{}", added["id"]);
    world.ok("DELETE", &path, &owner, &Value::Null);
    let seen = world.ok("GET", "addresses", &owner, &Value::Null);
    assert_eq!(seen["addresses"], json!([]), "what was seen before is gone");

    let viewer = world.add(&owner, "vic", Viewer);
    let activity = world.ok("GET", "activity", &viewer, &Value::Null);
    let deeds: Vec<(&str, &str, &str)> = activity["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|entry| {
            Some((
                entry["what"].as_str()?,
                entry["about"].as_str()?,
                entry["by"]["name"].as_str()?,
            ))
        })
        .filter(|(what, ..)| what.starts_with("address_"))
        .collect();
    assert_eq!(
        deeds,
        [
            ("address_removed", "shop.localhost", "ann"),
            ("address_added", "shop.localhost", "ann"),
        ]
    );
}

#[test]
fn who_may_only_look_reads_no_text_of_programs_about_the_gateway() {
    let world = World::empty();
    let owner = world.owner("ann");
    let viewer = world.add(&owner, "vic", Viewer);
    let refused = json!({
        "installed": true,
        "port": 80,
        "names": [],
        "refused": { "container": "c", "config": "{}", "message": "marker of caddy", "at": 0 }
    });
    std::fs::write(
        world.folder.data().join("gateway.json"),
        refused.to_string(),
    )
    .unwrap();
    let seen = world.ok("GET", "addresses", &viewer, &Value::Null);
    assert_eq!(seen["gateway"]["state"], "missing");
    assert_eq!(seen["gateway"]["refused"], "The details are for operators.");
    // The look is shared; what each reads of it is not.
    let seen = world.ok("GET", "addresses", &owner, &Value::Null);
    assert_eq!(seen["gateway"]["refused"], "marker of caddy");
}

#[test]
fn a_right_that_goes_while_a_change_of_an_address_is_under_way_stops_it() {
    let world = World::empty();
    let owner = world.owner("ann");
    let stack = world.stack_with_addresses();
    let kept = world.added_address(stack, "kept.localhost");
    world.free_name(stack, "free.localhost");
    let port = world.server.port;
    let changes: [(&str, String, String); 3] = [
        (
            "POST",
            "addresses".to_owned(),
            json!({ "stack": stack, "name": "new.localhost", "service": "web", "port": 8080 })
                .to_string(),
        ),
        ("DELETE", format!("addresses/{kept}"), String::new()),
        (
            "POST",
            "addresses/give".to_owned(),
            json!({ "stack": stack, "name": "free.localhost" }).to_string(),
        ),
    ];
    let before = world.ok("GET", "addresses", &owner, &Value::Null);
    let written = world.ok("GET", "activity", &owner, &Value::Null);

    let mut number = 0;
    for (method, path, body) in &changes {
        for signs_out in [false, true] {
            number += 1;
            let admin = world.add(&owner, &format!("bob{number}"), Admin);
            let (by, gone) = (owner.token.clone(), admin.clone());
            *world.folder.1.lock().unwrap() = Some(Box::new(move || {
                let reply = if signs_out {
                    send(port, "DELETE", "session", Some(&gone.token), "")
                } else {
                    let path = format!("people/{}", gone.id);
                    send(port, "PATCH", &path, Some(&by), r#"{"role":"viewer"}"#)
                };
                assert_eq!(reply.status, 200, "{}", reply.body);
            }));
            let reply = world.send(method, path, Some(&admin.token), body);
            let expected = if signs_out { 401 } else { 403 };
            assert_eq!(reply.status, expected, "{method} {path}: {}", reply.body);
        }
    }

    let after = world.ok("GET", "addresses", &owner, &Value::Null);
    assert_eq!(after["addresses"], before["addresses"]);
    let now = world.ok("GET", "activity", &owner, &Value::Null);
    let about_names = |all: &Value| {
        all.to_string().matches("_address").count()
            + all.to_string().matches("address_").count()
            + all.to_string().matches("name_given").count()
    };
    assert_eq!(about_names(&now), about_names(&written), "{now}");
}

#[test]
fn a_number_of_a_stack_is_never_taken_as_the_name_of_one() {
    let world = World::empty();
    let owner = world.owner("ann");
    let folder = std::fs::canonicalize(&world.folder.0).unwrap();
    let folder = folder.to_str().unwrap().to_owned();
    // A stack that is called what nobody has as a number.
    let settings = world.folder.0.join("orcargo.yaml");
    let text = std::fs::read_to_string(&settings).unwrap();
    std::fs::write(&settings, text.replace("name: shop", "name: \"77\"")).unwrap();
    let stack = world
        .accounts
        .with(|store| store.change(|change| change.add_stack(&folder, "orcargo.yaml", "dev", "77")))
        .unwrap()
        .unwrap()
        .0;
    world.free_name(stack, "free.localhost");
    for (path, body) in [
        (
            "addresses",
            json!({ "stack": 77, "name": "new.localhost", "service": "web", "port": 8080 }),
        ),
        (
            "addresses/give",
            json!({ "stack": 77, "name": "free.localhost" }),
        ),
    ] {
        let reply = world.send("POST", path, Some(&owner.token), &body.to_string());
        assert_eq!(reply.status, 404, "{path}: {}", reply.body);
    }
}

#[test]
fn a_look_that_hangs_holds_up_neither_the_list_nor_a_change() {
    let world = World::empty();
    let owner = world.owner("ann");
    let stack = world.stack_with_addresses();
    let kept = world.added_address(stack, "kept.localhost");
    let first = world.ok("GET", "addresses", &owner, &Value::Null);
    assert_eq!(first["seen_seconds_ago"], 0, "{first}");
    let released = Arc::new(AtomicBool::new(false));
    let (entered, inside) = mpsc::channel();
    let (release, wait) = mpsc::channel::<()>();
    let theirs = released.clone();
    *world.folder.1.lock().unwrap() = Some(Box::new(move || {
        entered.send(()).unwrap();
        // Not for ever, so that a server that holds the others up fails the test and ends.
        if wait.recv_timeout(Duration::from_secs(20)).is_err() {
            theirs.store(true, Ordering::SeqCst);
        }
    }));
    let (port, token) = (world.server.port, owner.token.clone());
    let look = std::thread::spawn(move || {
        let path = format!("addresses/{kept}/look");
        send(port, "POST", &path, Some(&token), "").status
    });
    inside.recv_timeout(Duration::from_secs(10)).unwrap();

    // More than the places there are for looking.
    for _ in 0..8 {
        world.ok("GET", "addresses", &owner, &Value::Null);
    }
    let new = json!({ "stack": stack, "name": "new.localhost", "service": "web", "port": 8080 });
    world.ok("POST", "addresses", &owner, &new);
    let old = world.ok("GET", "addresses", &owner, &Value::Null);
    assert_eq!(old["before_a_change"], true, "{old}");
    assert!(!old.to_string().contains("new.localhost"), "{old}");
    assert!(
        !released.load(Ordering::SeqCst),
        "somebody waited for the look"
    );

    release.send(()).unwrap();
    assert_eq!(look.join().unwrap(), 200);
    let now = world.ok("GET", "addresses", &owner, &Value::Null);
    assert_eq!(now.get("before_a_change"), None, "{now}");
    assert!(now.to_string().contains("new.localhost"), "{now}");
}

/// The folder of the one app that was made in this world.
fn app_folder(world: &World) -> std::path::PathBuf {
    let data = world.folder.data();
    let mut apps = std::fs::read_dir(&data)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            let name = path.file_name().unwrap().to_str().unwrap();
            name.starts_with("orcargo-app-")
        });
    let app = apps.next().unwrap();
    assert!(apps.next().is_none());
    app
}

#[test]
fn an_app_from_an_image_with_a_tag_can_be_updated_and_one_with_a_digest_stays() {
    let world = World::empty();
    let ann = world.owner("ann");
    let image = "registry.example.com:5000/team/app:1.4";
    let body = json!({ "name": "site", "image": image });
    let made = world.ok("POST", "apps/image", &ann, &body);
    assert_eq!(made["can_update"], true);
    let folder = app_folder(&world);
    let stack = crate::config::load(&folder.join(crate::config::FILE_NAME), None).unwrap();
    let set = &stack.settings;
    assert_eq!(set.version_setting.as_deref(), Some("APP_VERSION"));
    let update = set.update.as_ref().unwrap();
    assert_eq!(
        update.before_migrate.last().map(String::as_str),
        Some("docker compose pull app")
    );
    assert_eq!(update.migrate, [""; 0]);
    assert_eq!(update.after_migrate, ["docker compose up -d app"]);
    // Nothing promises a backup or a way to put data back.
    assert!(set.backup.is_none() && set.rollback.restore_database.is_empty());
    assert!(update.before_migrate.concat().contains("no backup"));

    let compose = std::fs::read_to_string(folder.join("compose.yaml")).unwrap();
    assert!(
        compose.contains("image: \"registry.example.com:5000/team/app:${APP_VERSION:?}\"\n"),
        "{compose}"
    );
    // It goes back to a version of choice, and Orcargo knows no data of it.
    let list = crate::versions::list(&stack, &crate::machine::Local::new(folder.clone())).unwrap();
    assert_eq!(
        (list.version.to_string().as_str(), list.data),
        ("1.4", false)
    );
    assert_eq!(list.earlier.len(), 0);
    // A variable of the owner leaves the version where an update finds and changes it.
    let path = format!("stacks/{}/variables", made["number"]);
    let variable = json!({ "name": "KEY", "value": "synthetic", "secret": false });
    world.ok("POST", &path, &ann, &variable);
    let version = json!({ "name": "APP_VERSION", "value": "2", "secret": false });
    let reply = world.send("POST", &path, Some(&ann.token), &version.to_string());
    assert_eq!(reply.status, 400, "{}", reply.body);
    let env = std::fs::read_to_string(folder.join(".env")).unwrap();
    let next = crate::version::with(&env, "APP_VERSION", &"1.5".parse().unwrap()).unwrap();
    assert!(next.starts_with("APP_VERSION=1.5\n") && next.contains("KEY="));
    std::fs::remove_dir_all(&folder).unwrap();

    let pinned = format!(
        "registry.example.com/team/app:1.4@sha256:{}",
        "a".repeat(64)
    );
    let body = json!({ "name": "pinned", "image": pinned });
    let made = world.ok("POST", "apps/image", &ann, &body);
    assert_eq!(made["can_update"], false);
    let folder = app_folder(&world);
    let stack = crate::config::load(&folder.join(crate::config::FILE_NAME), None).unwrap();
    assert!(stack.settings.version_setting.is_none() && stack.settings.update.is_none());
    let compose = std::fs::read_to_string(folder.join("compose.yaml")).unwrap();
    assert!(
        compose.contains(&format!("image: \"{pinned}\"\n")),
        "{compose}"
    );
    assert_eq!(std::fs::read_to_string(folder.join(".env")).unwrap(), "");
}

/// A panel that knows one app made in it, whose settings are this text. What it would start is kept.
fn panel_of_an_app(
    folder: &Folder,
    backup: &str,
) -> (Panel<Pretend>, Arc<std::sync::Mutex<Vec<String>>>) {
    let path = folder.0.join(crate::config::FILE_NAME);
    let text = format!(
        "version: 1\nname: site\nenvironments:\n  apps:\n    compose_file: compose.yaml\n    env_file: .env\n{backup}"
    );
    std::fs::write(&path, text).unwrap();
    let stack = crate::config::load(&path, None).unwrap();
    let listed = Listed {
        number: Number(3),
        name: stack.name.clone(),
        environment: stack.environment.clone(),
        folder: stack.folder.clone(),
        file: path,
        managed: true,
        state: State::Ok,
        stack: Some(stack),
    };
    let orders = Arc::<std::sync::Mutex<Vec<String>>>::default();
    let kept = orders.clone();
    let panel = Panel::listed(
        vec![listed],
        &|_| Pretend::default(),
        Box::new(move |_, _, order, _| {
            kept.lock().unwrap().push(order.to_owned());
            Ok(())
        }),
    );
    (panel, orders)
}

fn ann() -> Asker {
    Asker::Person {
        id: 1,
        name: "ann".to_owned(),
    }
}

#[test]
fn an_app_without_a_backup_is_removed_only_when_the_owner_says_that_there_is_none() {
    let folder = Folder::new();
    let (panel, orders) = panel_of_an_app(&folder, "");
    let begun = || crate::job::Jobs::of(&folder.stack()).read(1).is_ok();

    // Typing the name is not enough: nothing begins, and the answer says what is missing.
    let refused = panel
        .remove_app(Number(3), &ann(), "site".to_owned(), false)
        .unwrap_err();
    assert_eq!(refused.status, 409, "{}", refused.message);
    assert!(refused.message.contains("no backup of this app"));
    assert!(refused.message.contains("without_backup"));
    // The word does not stand in for the name.
    let refused = panel
        .remove_app(Number(3), &ann(), "shop".to_owned(), true)
        .unwrap_err();
    assert_eq!(refused.status, 400, "{}", refused.message);
    assert!(!begun() && orders.lock().unwrap().is_empty());

    panel
        .remove_app(Number(3), &ann(), "site".to_owned(), true)
        .unwrap();
    assert_eq!(
        *orders.lock().unwrap(),
        [r#"{"do":"remove_app","name":"site","without_backup":true}"#]
    );
    // The activity names it as what it is, with who asked.
    let begun = crate::job::Jobs::of(&folder.stack()).read(1).unwrap();
    assert_eq!(begun.title, "Remove app without a backup");
    assert_eq!(begun.by, Some(ann()));
}

#[test]
fn a_removed_app_stays_in_the_list_with_its_mark_and_leaves_the_problems() {
    let folder = Folder::new();
    let (panel, _) = panel_of_an_app(&folder, "");
    let caller = crate::asker::Caller::new(ann(), Viewer);
    let get = |path: &str| -> Value {
        let ask = crate::panel::Ask {
            caller: &caller,
            method: "GET",
            path,
            query: "",
            body: "",
        };
        serde_json::from_str(&panel.answer(ask).unwrap()).unwrap()
    };
    assert_eq!(get("stacks")[0].get("removed"), None);
    assert_eq!(get("problems")[0]["number"], 3);

    // What the removal writes when the containers are gone.
    let marks = crate::history::folder(&panel.sites()[0].ready.as_ref().ok().unwrap().stack);
    std::fs::create_dir_all(&marks).unwrap();
    std::fs::write(marks.join("removed"), "1800000000").unwrap();

    // The list keeps it, so that the activity can still open its changes; the page hides it.
    let stacks = get("stacks");
    assert_eq!(stacks[0]["number"], 3);
    assert_eq!(stacks[0]["removed"], true);
    // Nothing of it is left to watch: it is no line of the problems, not even an unwatched one.
    assert_eq!(get("problems"), json!([]));
    // It cannot be removed a second time.
    let again = panel
        .remove_app(Number(3), &ann(), "site".to_owned(), true)
        .unwrap_err();
    assert_eq!(again.status, 409, "{}", again.message);
}

#[test]
fn an_app_with_a_backup_command_refuses_a_removal_that_asks_for_none() {
    let folder = Folder::new();
    let backup =
        "    backup: {max_age: 1d, last_backup_command: ./last.sh, command: ./backup.sh}\n";
    let (panel, orders) = panel_of_an_app(&folder, backup);
    let refused = panel
        .remove_app(Number(3), &ann(), "site".to_owned(), true)
        .unwrap_err();
    assert_eq!(refused.status, 400, "{}", refused.message);
    assert!(refused.message.contains("always made"));
    assert!(orders.lock().unwrap().is_empty());

    panel
        .remove_app(Number(3), &ann(), "site".to_owned(), false)
        .unwrap();
    // The order of a removal with a backup is what it always was.
    assert_eq!(
        *orders.lock().unwrap(),
        [r#"{"do":"remove_app","name":"site"}"#]
    );
    let begun = crate::job::Jobs::of(&folder.stack()).read(1).unwrap();
    assert_eq!(begun.title, "Remove app");
}

#[test]
fn only_an_owner_who_gave_the_password_again_may_ask_for_a_removal_without_a_backup() {
    let world = World::empty();
    let ann = world.owner("ann");
    let image = json!({ "name": "site", "image": "nginx:1.28" });
    let made = world.ok("POST", "apps/image", &ann, &image);
    let path = format!("stacks/{}/remove", made["number"]);
    let body = json!({ "name": "site", "without_backup": true }).to_string();
    for (name, role) in [("adam", Admin), ("otto", Operator), ("vera", Viewer)] {
        let member = world.add(&ann, name, role);
        let reply = world.send("POST", &path, Some(&member.token), &body);
        assert_eq!(reply.status, 403, "{name}: {}", reply.body);
    }
    // A key is no person, and never more than an operator.
    let (key, _) = world.key(&ann, Operator);
    let reply = world.send("POST", &path, Some(&key), &body);
    assert_eq!(reply.status, 403, "{}", reply.body);
    // Long after signing in, the owner gives the password again first.
    world.clock.fetch_add(3600, Ordering::SeqCst);
    let reply = world.send("POST", &path, Some(&ann.token), &body);
    assert_eq!(reply.status, 403, "{}", reply.body);
    assert_eq!(reply.json(), json!({ "needs": "confirm" }));
    // Only the word itself is taken: another type is no request at all.
    let confirm = json!({ "password": PASSWORD });
    world.ok("POST", "me/confirm", &ann, &confirm);
    let odd = json!({ "name": "site", "without_backup": "yes" }).to_string();
    let reply = world.send("POST", &path, Some(&ann.token), &odd);
    assert_eq!(reply.status, 400, "{}", reply.body);
    std::fs::remove_dir_all(app_folder(&world)).unwrap();
}

#[test]
fn only_an_owner_who_gave_the_password_again_may_put_a_database_back() {
    let world = World::empty();
    let ann = world.owner("ann");
    let restore =
        json!({ "do": "rollback", "database": "restore", "without_backup": true }).to_string();
    let order = |bearer: &str, body: &str| world.send("POST", "stacks/0/act", Some(bearer), body);
    let otto = world.add(&ann, "otto", Operator);
    let adam = world.add(&ann, "adam", Admin);
    let (key, _) = world.key(&ann, Operator);
    let to_backup = json!({ "do": "restore", "backup": "a.sql", "made": 1, "name": "shop", "without_backup": true })
        .to_string();
    let to_version = json!({ "do": "back_to", "version": "1.0", "data": { "restore": { "made": 1, "name": "shop", "without_backup": true } } })
        .to_string();
    for who in [&otto.token, &adam.token, &key] {
        // Written in another way it is the same order.
        for body in [
            &restore,
            &restore.replace("restore", "r\\u0065store"),
            &to_backup,
            &to_version,
        ] {
            let reply = order(who, body);
            assert_eq!(reply.status, 403, "{}", reply.body);
        }
    }
    world.clock.fetch_add(3600, Ordering::SeqCst);
    for body in [&restore, &to_backup, &to_version] {
        let reply = order(&ann.token, body);
        assert_eq!(reply.json(), json!({ "needs": "confirm" }));
    }
    assert_eq!(Jobs::of(&world.folder.stack()).last().unwrap(), 0);

    world.ok("POST", "me/confirm", &ann, &json!({ "password": PASSWORD }));
    for (body, said) in [
        (
            to_version.replace("shop", "other"),
            "not the name of this stack",
        ),
        (
            to_version.replace(",\"without_backup\":true", ""),
            "without_backup",
        ),
    ] {
        let reply = order(&ann.token, &body);
        assert!(
            reply.status != 200 && reply.body.contains(said),
            "{}",
            reply.body
        );
    }
    let reply = order(&ann.token, &restore);
    assert_eq!(reply.status, 200, "{}", reply.body);
    let begun = Jobs::of(&world.folder.stack()).read(1).unwrap();
    assert_eq!(begun.title, "Go back without a backup");
}

#[test]
fn a_deployment_from_the_page_needs_the_password_again() {
    let world = World::empty();
    let ann = world.owner("ann");
    let body = json!({ "environment": "production", "override": "the shop is down" }).to_string();
    let order = || world.send("POST", "workspace/deploy", Some(&ann.token), &body);
    world.clock.fetch_add(3600, Ordering::SeqCst);
    let reply = order();
    assert_eq!(
        (reply.status, reply.json()),
        (403, json!({ "needs": "confirm" }))
    );
    // Reading a review changes nothing, so it does not ask. This panel has no workspace.
    let review = world.send("POST", "workspace/review", Some(&ann.token), &body);
    assert_eq!(review.status, 404, "{}", review.body);

    world.ok("POST", "me/confirm", &ann, &json!({ "password": PASSWORD }));
    assert_eq!(order().status, 404);
}

#[test]
fn an_operator_still_goes_back_with_the_database_as_it_is() {
    let world = World::empty();
    let ann = world.owner("ann");
    let otto = world.add(&ann, "otto", Operator);
    for (keep, title) in [
        (json!({ "do": "rollback", "database": "keep" }), "Go back"),
        (
            json!({ "do": "back_to", "version": "1.0", "data": "keep" }),
            "Go back to 1.0, keep the data",
        ),
    ] {
        let reply = world.send("POST", "stacks/0/act", Some(&otto.token), &keep.to_string());
        assert_eq!(reply.status, 200, "{}", reply.body);
        let jobs = Jobs::of(&world.folder.stack());
        assert_eq!(jobs.read(jobs.last().unwrap()).unwrap().title, title);
    }
}

#[test]
fn an_owner_who_gave_the_password_again_chooses_how_many_backups_stay() {
    let world = World::empty();
    let ann = world.owner("ann");
    let made = world.ok(
        "POST",
        "apps/catalogue",
        &ann,
        &json!({ "name": "store", "recipe": "valkey" }),
    );
    let path = format!("stacks/{}/backups", made["number"]);
    let folder = app_folder(&world);
    let backups = folder.join("backups");
    std::fs::create_dir(&backups).unwrap();
    std::fs::write(backups.join("manual.AAAAAAA1"), "0123456789").unwrap();
    std::fs::write(backups.join("update-1700000000.tar"), "01234").unwrap();
    std::fs::write(backups.join(".partial.BBBBBBBB"), "012").unwrap();
    std::fs::write(backups.join("notes.txt"), "not of Orcargo").unwrap();

    // Everybody who may look sees how much is kept; nothing was chosen, so all stay.
    let vera = world.add(&ann, "vera", Viewer);
    let all = json!({
        "archives": 2, "bytes": 15, "unfinished": 1, "unfinished_bytes": 3,
        "keep": null, "least": 2, "most": 1000, "times": [], "next": null
    });
    assert_eq!(world.ok("GET", &path, &vera, &json!(null)), all);

    let three = json!({ "keep": 3 }).to_string();
    for (name, role) in [("adam", Admin), ("otto", Operator)] {
        let member = world.add(&ann, name, role);
        let reply = world.send("POST", &path, Some(&member.token), &three);
        assert_eq!(reply.status, 403, "{name}: {}", reply.body);
    }
    let reply = world.send("POST", &path, Some(&vera.token), &three);
    assert_eq!(reply.status, 403, "{}", reply.body);
    let (key, _) = world.key(&ann, Operator);
    let reply = world.send("POST", &path, Some(&key), &three);
    assert_eq!(reply.status, 403, "{}", reply.body);
    // Long after signing in, the owner gives the password again first.
    world.clock.fetch_add(3600, Ordering::SeqCst);
    let reply = world.send("POST", &path, Some(&ann.token), &three);
    assert_eq!(reply.json(), json!({ "needs": "confirm" }));
    world.ok("POST", "me/confirm", &ann, &json!({ "password": PASSWORD }));

    // One archive alone is never enough, and a request that names no number is none.
    for odd in [
        json!({ "keep": 1 }),
        json!({ "keep": 0 }),
        json!({ "keep": 1001 }),
        json!({ "keep": "3" }),
        json!({}),
        json!({ "keep": 3, "now": true }),
    ] {
        let reply = world.send("POST", &path, Some(&ann.token), &odd.to_string());
        assert_eq!(reply.status, 400, "{odd}: {}", reply.body);
    }
    assert_eq!(world.ok("GET", &path, &ann, &json!(null)), all);

    world.ok("POST", &path, &ann, &json!({ "keep": 3 }));
    assert_eq!(world.ok("GET", &path, &vera, &json!(null))["keep"], 3);
    let choice = folder.join(".orcargo/default/backups-kept");
    assert_eq!(std::fs::read_to_string(&choice).unwrap(), "3\n");
    // Choosing removes nothing: that waits for the next backup that is made.
    assert_eq!(std::fs::read_dir(&backups).unwrap().count(), 4);
    world.ok("POST", &path, &ann, &json!({ "keep": null }));
    assert_eq!(std::fs::read_to_string(&choice).unwrap(), "all\n");
    assert_eq!(world.ok("GET", &path, &ann, &json!(null)), all);

    let activity = world.send("GET", "activity", Some(&ann.token), "").body;
    let number = &made["number"];
    for about in ["the newest 3", "all"] {
        let entry = format!(r#""what":"backups_kept","about":"{number}: store default, {about}""#);
        assert!(activity.contains(&entry), "{entry}: {activity}");
    }

    // A choice that cannot be read is not a number, and a folder that cannot be read is not empty.
    std::fs::write(&choice, "1\n").unwrap();
    std::fs::remove_dir_all(&backups).unwrap();
    std::os::unix::fs::symlink(&folder, &backups).unwrap();
    let unknown = world.ok("GET", &path, &ann, &json!(null));
    assert_eq!(
        unknown,
        json!({
            "archives": null, "bytes": null, "unfinished": null, "unfinished_bytes": null,
            "keep": null, "keep_unknown": true, "least": 2, "most": 1000,
            "times": [], "next": null
        })
    );
    std::fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn an_owner_who_gave_the_password_again_chooses_when_backups_are_made() {
    let world = World::empty();
    let ann = world.owner("ann");
    let made = world.ok(
        "POST",
        "apps/catalogue",
        &ann,
        &json!({ "name": "store", "recipe": "valkey" }),
    );
    let number = &made["number"];
    let (shown, path) = (
        format!("stacks/{number}/backups"),
        format!("stacks/{number}/backup-times"),
    );
    let twice = json!({ "times": ["14:00", "02:30", "02:30"] });
    let adam = world.add(&ann, "adam", Admin);
    let reply = world.send("POST", &path, Some(&adam.token), &twice.to_string());
    assert_eq!(reply.status, 403, "{}", reply.body);
    world.clock.fetch_add(3600, Ordering::SeqCst);
    let reply = world.send("POST", &path, Some(&ann.token), &twice.to_string());
    assert_eq!(reply.json(), json!({ "needs": "confirm" }));
    world.ok("POST", "me/confirm", &ann, &json!({ "password": PASSWORD }));
    let many: Vec<String> = (0..25).map(|minute| format!("02:{minute:02}")).collect();
    for odd in [
        json!({}),
        json!({ "times": ["2:30"] }),
        json!({ "times": ["24:00"] }),
        json!({ "times": "02:30" }),
        json!({ "times": many }),
        json!({ "times": ["02:30"], "now": true }),
    ] {
        let reply = world.send("POST", &path, Some(&ann.token), &odd.to_string());
        assert_eq!(reply.status, 400, "{odd}: {}", reply.body);
    }
    let file = app_folder(&world).join(".orcargo/default/backup-times");
    assert!(!file.exists());

    world.ok("POST", &path, &ann, &twice);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "02:30 14:00\n");
    let seen = world.ok("GET", &shown, &adam, &json!(null));
    assert_eq!(seen["times"], json!(["02:30", "14:00"]));
    assert!(seen["next"].is_u64(), "{seen}");
    // What cannot be read is not the same as no backups.
    std::fs::write(&file, "soon\n").unwrap();
    let seen = world.ok("GET", &shown, &ann, &json!(null));
    assert_eq!(seen["times"], json!(null));
    world.ok("POST", &path, &ann, &json!({ "times": [] }));
    let seen = world.ok("GET", &shown, &ann, &json!(null));
    assert_eq!((&seen["times"], &seen["next"]), (&json!([]), &json!(null)));

    let activity = world.send("GET", "activity", Some(&ann.token), "").body;
    for about in ["02:30 14:00", "none"] {
        let entry = format!(r#""what":"backup_times","about":"{number}: store default, {about}""#);
        assert!(activity.contains(&entry), "{entry}: {activity}");
    }
}

#[test]
fn the_backups_of_an_app_that_orcargo_wrote_no_backup_command_for_are_not_guessed() {
    let world = World::empty();
    let ann = world.owner("ann");
    let image = json!({ "name": "site", "image": "nginx:1.28" });
    let made = world.ok("POST", "apps/image", &ann, &image);
    let path = format!("stacks/{}/backups", made["number"]);
    let reply = world.send("GET", &path, Some(&ann.token), "");
    assert_eq!(reply.status, 409, "{}", reply.body);
    let two = json!({ "keep": 2 }).to_string();
    let reply = world.send("POST", &path, Some(&ann.token), &two);
    assert_eq!(reply.status, 409, "{}", reply.body);
    // A stack that was not made in the panel has no such address at all.
    let reply = world.send("GET", "stacks/0/backups", Some(&ann.token), "");
    assert_eq!(reply.status, 404, "{}", reply.body);
    std::fs::remove_dir_all(app_folder(&world)).unwrap();
}
