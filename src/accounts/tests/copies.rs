//! The storage for the copies of the panel: the addresses, what never leaves them, and what is kept. Docker is a
//! pretend one; nothing leaves this machine.

use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;

use serde_json::{json, Value};

use super::{Member, World, T};
use crate::asker::Role::{Admin, Viewer};
use crate::{copies, panel_copies};

const SECRET: &str = "invented/secret+key";
const PASSPHRASE: &str = "invented words to seal";

pub(super) fn storage() -> Value {
    json!({
        "address": "https://s3.example.com",
        "bucket": "copies",
        "folder": "my-server",
        "region": "",
        "key": "server",
        "secret": SECRET,
        "passphrase": PASSPHRASE,
    })
}

fn files(world: &World) -> PathBuf {
    world.folder.data().join(".orcargo/panel")
}

fn look(world: &World, who: &Member) -> Value {
    world.ok("GET", "copies", who, &Value::Null)
}

fn tells(text: &str) -> bool {
    text.contains(SECRET) || text.contains(PASSPHRASE)
}

#[test]
fn an_owner_sets_sends_and_removes_the_storage_and_nothing_gives_it_back() {
    let world = World::empty();
    let ann = world.owner("ann");
    let vic = world.add(&ann, "vic", Viewer);
    let adam = world.add(&ann, "adam", Admin);
    assert_eq!(look(&world, &vic), json!({ "set": false }));
    let early = world.send("POST", "copies/send", Some(&ann.token), "");
    assert_eq!(
        (early.status, early.body.as_str()),
        (409, "no storage is set")
    );

    let made = world.ok("POST", "copies", &ann, &storage());
    assert_eq!(made, json!({ "new": false }));
    let state = json!({ "set": true, "sent": null, "sending": false, "problem": null });
    for who in [&ann, &adam, &vic] {
        assert_eq!(look(&world, who), state);
    }
    let kept = files(&world).join("backup-copy.env");
    let rights = std::fs::metadata(&kept).unwrap().permissions().mode();
    assert_eq!(rights & 0o777, 0o600);
    assert!(tells(&std::fs::read_to_string(&kept).unwrap()));
    assert!(!files(&world).join("backup-copy.new.env").exists());

    let sent = world.ok("POST", "copies/send", &ann, &Value::Null);
    assert_eq!(sent, json!({ "bytes": 3000 }));
    assert_eq!(look(&world, &vic)["sent"], T);
    // The keys go to Docker in a file, never as an argument or a variable that others can read.
    let calls = world.restic.calls.lock().unwrap().join("\n");
    assert!(calls.contains("--env-file") && !tells(&calls), "{calls}");

    world.ok("DELETE", "copies", &ann, &Value::Null);
    assert_eq!(look(&world, &ann), json!({ "set": false }));
    assert!(!kept.exists());
    // Taking away what is not there is no change to write down.
    world.ok("DELETE", "copies", &ann, &Value::Null);

    let seen = world.ok("GET", "activity", &adam, &Value::Null);
    assert!(!tells(&seen.to_string()) && !seen.to_string().contains("example.com"));
    let ours: Vec<(&str, &str)> = seen["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|entry| entry["about"] == "s3")
        .map(|entry| {
            let who = entry["by"]["name"].as_str().unwrap();
            (entry["what"].as_str().unwrap(), who)
        })
        .collect();
    let expected = ["copies_removed", "copy_sent", "copies_set"];
    assert_eq!(ours, expected.map(|what| (what, "ann")));
}

#[test]
fn a_storage_that_does_not_open_is_not_kept_and_the_one_before_stays() {
    let world = World::empty();
    let ann = world.owner("ann");
    world.ok("POST", "copies", &ann, &storage());
    let kept = files(&world).join("backup-copy.env");
    let before = std::fs::read_to_string(&kept).unwrap();
    let mut other = storage();
    other["folder"] = json!("other");
    for (answer, word) in [("12", "this passphrase"), ("1", "the storage says no")] {
        *world.restic.look.lock().unwrap() = answer;
        let reply = world.send("POST", "copies", Some(&ann.token), &other.to_string());
        assert_eq!(reply.status, 400, "{}", reply.body);
        assert!(
            reply.body.contains(word) && !tells(&reply.body),
            "{}",
            reply.body
        );
        assert_eq!(std::fs::read_to_string(&kept).unwrap(), before);
        assert!(!files(&world).join("backup-copy.new.env").exists());
    }
    // What was sent is refused by the name of its field only.
    other["secret"] = json!(format!("{SECRET}\nRESTIC_X=y"));
    let reply = world.send("POST", "copies", Some(&ann.token), &other.to_string());
    assert_eq!(reply.status, 400);
    assert!(reply.body.contains("secret key") && !tells(&reply.body));
}

#[test]
fn while_a_copy_is_being_sent_nothing_else_happens_to_the_storage() {
    let world = World::empty();
    let ann = world.owner("ann");
    world.ok("POST", "copies", &ann, &storage());
    let busy = copies::hold(&panel_copies::own(&world.folder.data())).unwrap();
    assert_eq!(look(&world, &ann)["sending"], true);
    let body = storage().to_string();
    for (method, path, body) in [
        ("POST", "copies", body.as_str()),
        ("POST", "copies/send", ""),
        ("DELETE", "copies", ""),
    ] {
        let reply = world.send(method, path, Some(&ann.token), body);
        assert_eq!(reply.status, 409, "{method} {path}: {}", reply.body);
    }
    drop(busy);
    world.ok("POST", "copies/send", &ann, &Value::Null);
}
