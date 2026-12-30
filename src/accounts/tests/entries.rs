//! What an app from code says about itself: who may read and set it, what is refused, and what begins with it.

use std::path::PathBuf;

use serde_json::{json, Value};

use super::git::OPEN;
use super::{Member, World};
use crate::asker::Role;
use crate::job::{Jobs, Order};
use crate::stacks;

fn app(world: &World, ann: &Member, entries: &Value) -> (String, PathBuf) {
    let app = json!({ "name": "blog", "git": { "address": OPEN }, "entries": entries });
    let made = world.ok("POST", "apps/git", ann, &app);
    let apps = world.accounts.with(|store| stacks::listed(store)).unwrap();
    let folder = apps[0].folder.clone();
    (format!("stacks/{}/entries", made["number"]), folder)
}

fn sent(world: &World, who: &Member, path: &str, entries: &Value) -> (u16, String) {
    let reply = world.send("POST", path, Some(&who.token), &entries.to_string());
    (reply.status, reply.body)
}

#[test]
fn an_app_is_made_with_its_answers_and_changes_them_in_a_change_of_its_own() {
    let world = World::empty();
    let ann = world.owner("ann");
    let entries = json!({ "data": "/data", "before": null, "health": "3000/health" });
    let (path, folder) = app(&world, &ann, &entries);
    assert_eq!(world.ok("GET", &path, &ann, &Value::Null), entries);
    let compose = std::fs::read_to_string(folder.join("compose.yaml")).unwrap();
    assert!(compose.contains("data:/data"), "{compose}");

    let next = json!({ "data": "/data", "before": "./migrate" });
    let begun = world.ok("POST", &path, &ann, &next);
    let stack = crate::config::load(&folder.join("orcargo.yaml"), None).unwrap();
    let job = Jobs::of(&stack)
        .read(begun["id"].as_u64().unwrap())
        .unwrap();
    assert_eq!(job.title, "Set data folder, command and health page");
}

#[test]
fn an_answer_that_cannot_be_used_makes_no_app_and_begins_nothing() {
    let world = World::empty();
    let ann = world.owner("ann");
    let bad = [
        (json!({ "data": "/etc" }), "data folder"),
        (json!({ "data": "" }), "data folder"),
        (json!({ "before": "a\nb" }), "command before a start"),
        (json!({ "health": "http://localhost" }), "health page"),
    ];
    for (entries, about) in &bad {
        let new = json!({ "name": "blog", "git": { "address": OPEN }, "entries": entries });
        let (status, why) = sent(&world, &ann, "apps/git", &new);
        assert_eq!(status, 400, "{why}");
        assert!(why.contains(about), "{why}");
    }
    assert!(world
        .accounts
        .with(|store| stacks::listed(store))
        .unwrap()
        .is_empty());

    let (path, folder) = app(&world, &ann, &json!({ "data": "/data" }));
    let taken_away = (json!({ "health": "3000/" }), "lose its data");
    for (entries, about) in bad.iter().chain([&taken_away]) {
        let (status, why) = sent(&world, &ann, &path, entries);
        assert_eq!(status, 400, "{why}");
        assert!(why.contains(about), "{why}");
    }
    let stack = crate::config::load(&folder.join("orcargo.yaml"), None).unwrap();
    assert_eq!(Jobs::of(&stack).last().unwrap(), 0);
}

#[test]
fn only_an_owner_sets_them_and_only_for_an_app_whose_files_are_as_orcargo_made_them() {
    let world = World::empty();
    let ann = world.owner("ann");
    let adam = world.add(&ann, "adam", Role::Admin);
    let (path, folder) = app(&world, &ann, &Value::Null);
    let data = json!({ "data": "/data" });
    assert_eq!(sent(&world, &adam, &path, &data).0, 403);
    assert_eq!(sent(&world, &ann, "stacks/99/entries", &data).0, 404);

    let image = json!({ "name": "site", "image": "nginx:1.28" });
    let site = world.ok("POST", "apps/image", &ann, &image);
    let other = format!("stacks/{}/entries", site["number"]);
    assert_eq!(sent(&world, &ann, &other, &data).0, 409);

    let file = folder.join("compose.yaml");
    let compose = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, compose + "# mine\n").unwrap();
    let (status, why) = sent(&world, &ann, &path, &data);
    assert_eq!(status, 409, "{why}");
    assert!(why.contains("changed by hand"), "{why}");
}

#[test]
fn an_order_of_the_page_brings_them_whole() {
    let order: Order =
        serde_json::from_str(r#"{"do":"entries","entries":{"data":"/data"}}"#).unwrap();
    assert!(order.is_entries());
    // The program that carries it out checks them again.
    for wrong in [
        r#"{"do":"entries","entries":{"data":"/etc"}}"#,
        r#"{"do":"entries","entries":{"start":"sh"}}"#,
        r#"{"do":"entries"}"#,
    ] {
        assert!(serde_json::from_str::<Order>(wrong).is_err(), "{wrong}");
    }
}
