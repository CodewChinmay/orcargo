//! Putting the two histories together, and what can be done after each ending.

use super::*;
use crate::job::{Followed, Reached};
use crate::progress::ReleaseRef;

const NOW: u64 = 1_800_000_000;
const LOST: &str = "the deployment log ended before Orcargo saw the result";
/// Numbers of two deployments.
const ONE: &str = "11111111111111111111111111111111";
const TWO: &str = "22222222222222222222222222222222";

fn stack() -> Stack {
    let yaml = "
version: 1
name: shop
environments:
  production:
    compose_file: compose.yaml
    env_file: .env
    version_setting: SHOP_IMAGE
    backup: {max_age: 1d, last_backup_command: ./last.sh}
    install: [docker compose up -d]
    update: {before_migrate: [./backup.sh], migrate: [./migrate.sh], after_migrate: [docker compose up -d]}
    rollback: {restore_database: [./restore.sh]}
    server: {address: shop-production, folder: /srv/shop, tag_prefix: v}
";
    let folder = std::env::temp_dir().join(format!(
        "orcargo-timeline-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join(crate::config::FILE_NAME);
    std::fs::write(&path, yaml).unwrap();
    let mut stack = crate::config::load(&path, None).unwrap();
    std::fs::remove_dir_all(&folder).unwrap();
    stack.folder = "/home/ann/shop".into();
    stack
}

fn started(time: u64, kind: &str, from: &str, to: &str, before: &str) -> String {
    format!(
        r#"{{"event":"started","time":{time},"kind":"{kind}","from":"{from}","to":"{to}","first":{time},"before":{before}}}"#
    )
}

/// The same event, with the number of a deployment.
fn numbered(event: &str, number: &str) -> String {
    let event = event.strip_suffix('}').unwrap();
    format!(r#"{event},"deployment":"{number}"}}"#)
}

fn touched(time: u64) -> String {
    format!(r#"{{"event":"database_touched","time":{time}}}"#)
}

fn finished(time: u64, ending: &str, message: &str) -> String {
    format!(r#"{{"event":"finished","time":{time},"ending":"{ending}","message":"{message}"}}"#)
}

/// An update to 1.2.0 that reached the database, and how it ended.
fn update(at: u64, ending: &str) -> Vec<String> {
    vec![
        started(at, "update", "1.1.0", "1.2.0", "null"),
        touched(at + 10),
        finished(at + 20, ending, ""),
    ]
}

/// The same, sent by a deployment.
fn sent(number: &str, at: u64, ending: &str) -> Vec<String> {
    let mut lines = update(at, ending);
    lines[0] = numbered(&lines[0], number);
    lines
}

fn told(lines: &[String], lock: Lock) -> Told {
    Told::History {
        history: History::parse(&lines.join("\n")),
        unread: 0,
        lock,
        backed_up: None,
        unsaid: None,
    }
}

/// A deployment of 1.2.0 with this number, whose work on the server was started at `at`.
fn job(number: &str, id: u64, at: u64, finished: Option<u64>, problem: Option<&str>) -> Job {
    let reached = |stage, time| Reached { stage, time };
    Job {
        id,
        title: "Deploy 1.2.0".to_owned(),
        started: at - 20,
        finished,
        problem: problem.map(Into::into),
        by: Some(Asker::Terminal {
            user: "ann".to_owned(),
            key: None,
        }),
        followed: Followed {
            origin: Some(Ordered::Terminal),
            stages: vec![
                reached(Stage::Review, at - 20),
                reached(Stage::Approval, at - 15),
                reached(Stage::Send, at - 5),
                reached(Stage::Start, at),
                reached(Stage::Server, at + 1),
            ],
            release: Some(ReleaseRef {
                version: "1.2.0".parse().unwrap(),
                revision: "0".repeat(40),
                review: "0".repeat(64),
                address: "shop-production".to_owned(),
                folder: "/srv/shop".to_owned(),
                deployment: number.to_owned(),
            }),
            ..Followed::default()
        },
        ..Job::default()
    }
}

fn of(told: Told, jobs: &[Job]) -> Timeline {
    Timeline::of(told, jobs, &stack(), NOW)
}

/// The number of the job, the kind and the ending of each entry.
fn short(timeline: &Timeline) -> Vec<(Option<u64>, Kind, Ending)> {
    timeline
        .entries
        .iter()
        .map(|entry| (entry.job, entry.kind, entry.ending))
        .collect()
}

fn commands(timeline: &Timeline) -> Vec<&str> {
    let recovery = timeline.recovery.as_ref().unwrap();
    let options = recovery.options.iter();
    options.map(|option| option.command.as_str()).collect()
}

const KEEP: &str = "orcargo rollback --database keep --env production";
const RESTORE: &str = "orcargo rollback --database restore --env production";
const AGAIN: &str = "orcargo update 1.2.0 --env production";

#[test]
fn one_deployment_is_one_entry_and_the_server_says_how_it_ended() {
    // The connection was lost; the server went on and succeeded.
    let jobs = [job(ONE, 7, 1_000, Some(1_005), Some(LOST))];
    let timeline = of(told(&sent(ONE, 1_003, "succeeded"), Lock::Free), &jobs);
    assert_eq!(
        short(&timeline),
        [(Some(7), Kind::Update, Ending::Succeeded)]
    );
    let entry = &timeline.entries[0];
    assert_eq!((entry.started, entry.finished), (1_003, Some(1_023)));
    assert_eq!(entry.origin, Origin::Terminal);
    // The connection was lost here, and that is over: the server finished it.
    assert_eq!(entry.message, None);
    let recovery = timeline.recovery.as_ref().unwrap();
    assert_eq!(recovery.active.as_deref(), Some("1.2.0"));
    assert_eq!(recovery.settled, Some(true));
    assert_eq!(recovery.restore_point, Some(1_013));
    assert_eq!(commands(&timeline), [KEEP, RESTORE]);
    assert_eq!(timeline.exit_code(), 0);
}

#[test]
fn two_attempts_of_one_version_each_keep_their_own_deployment_whatever_the_clocks_say() {
    let jobs = [
        job(ONE, 1, 1_000, Some(1_005), Some(LOST)),
        job(TWO, 2, 1_100, Some(1_140), None),
    ];
    // The clock of the server is an hour ahead.
    let lines = [sent(ONE, 4_603, "failed"), sent(TWO, 4_704, "succeeded")].concat();
    let timeline = of(told(&lines, Lock::Free), &jobs);
    assert_eq!(
        short(&timeline),
        [
            (Some(2), Kind::Update, Ending::Succeeded),
            (Some(1), Kind::Update, Ending::Failed)
        ]
    );
    // The first one never began there: the entry of the second is not given to it.
    let timeline = of(told(&sent(TWO, 1_104, "succeeded"), Lock::Free), &jobs);
    assert_eq!(
        short(&timeline),
        [
            (Some(2), Kind::Update, Ending::Succeeded),
            (Some(1), Kind::Deploy, Ending::Unknown)
        ]
    );
}

#[test]
fn without_the_same_number_both_are_shown() {
    let at = 1_000;
    let deployed = |number| [job(number, 1, at, Some(1_030), None)];
    for (lines, jobs) in [
        // The server is older, the file here is older, and they name different ones.
        (update(at, "succeeded"), deployed(ONE)),
        (sent(ONE, at, "succeeded"), deployed("")),
        (sent(ONE, at, "succeeded"), deployed(TWO)),
        (update(at, "succeeded"), deployed("")),
    ] {
        let timeline = of(told(&lines, Lock::Free), &jobs);
        assert_eq!(timeline.entries.len(), 2);
        assert!(timeline
            .entries
            .iter()
            .any(|one| one.origin == Origin::Server));
    }
    // A number that stands there twice proves nothing.
    let lines = [sent(ONE, at, "failed"), sent(ONE, 2_000, "succeeded")].concat();
    let timeline = of(told(&lines, Lock::Free), &deployed(ONE));
    assert_eq!(timeline.entries.len(), 3);
}

#[test]
fn a_file_of_an_older_orcargo_is_understood() {
    let mut old = job("", 3, 1_000, Some(1_030), None);
    old.followed = Followed::default();
    let timeline = of(told(&[], Lock::Free), &[old.clone()]);
    assert_eq!(timeline.entries[0].origin, Origin::Panel);
    assert_eq!(timeline.entries[0].ending, Ending::Succeeded);

    old.problem = Some(DeployError::Refused.to_string().into());
    let timeline = of(told(&[], Lock::Free), &[old]);
    assert_eq!(timeline.entries[0].ending, Ending::Stopped);
    assert_eq!(timeline.entries[0].database, Database::Unchanged);
}

#[test]
fn a_deployment_that_only_this_machine_knows_never_looks_better_than_it_was_seen() {
    let ending = |job: Job| {
        let timeline = of(Told::Unreachable("no route".to_owned()), &[job]);
        assert_eq!(timeline.exit_code(), 2);
        assert!(timeline.recovery.is_none());
        let entry = &timeline.entries[0];
        (entry.ending, entry.database)
    };
    let unknown = Database::Unknown;
    assert_eq!(
        ending(job(ONE, 1, 1_000, Some(1_030), Some(LOST))),
        (Ending::Unknown, unknown)
    );
    let failed = DeployError::Failed("/srv/shop".to_owned()).to_string();
    assert_eq!(
        ending(job(ONE, 1, 1_000, Some(1_030), Some(&failed))),
        (Ending::Failed, unknown)
    );
    assert_eq!(
        ending(job(ONE, 1, 1_000, None, Some("it stopped"))),
        (Ending::Interrupted, unknown)
    );
    // Nothing was started there.
    let mut early = job(ONE, 1, 1_000, Some(1_030), Some("no such tag"));
    early.followed.stages.truncate(2);
    assert_eq!(
        ending(early.clone()),
        (Ending::Stopped, Database::Unchanged)
    );
    early.finished = None;
    assert_eq!(ending(early), (Ending::Interrupted, Database::Unchanged));
}

#[test]
fn a_change_without_an_end_runs_only_while_the_lock_is_held() {
    let open = [started(1_000, "update", "1.1.0", "1.2.0", "null")];
    let seen = |lock| {
        let timeline = of(told(&open, lock), &[]);
        let entry = &timeline.entries[0];
        let recovery = timeline.recovery.as_ref().unwrap();
        assert_eq!(recovery.active, None);
        let note = recovery.options.first().map(|one| one.note.clone());
        (entry.ending, entry.database, recovery.settled, note)
    };
    let (ending, database, settled, note) = seen(Lock::Held);
    assert_eq!((ending, database), (Ending::Running, Database::Unknown));
    // Nothing to choose while it works.
    assert_eq!((settled, note), (None, None));

    let (ending, database, settled, note) = seen(Lock::Free);
    assert_eq!(
        (ending, database),
        (Ending::Interrupted, Database::Unchanged)
    );
    assert_eq!(settled, Some(false));
    assert!(!note.unwrap().contains("First see"));

    let (ending, database, settled, note) = seen(Lock::Unknown);
    assert_eq!((ending, database), (Ending::Unknown, Database::Unknown));
    assert_eq!(settled, None);
    assert!(note.unwrap().contains("orcargo status"));
    assert_eq!(
        commands(&of(told(&open, Lock::Free), &[])),
        [AGAIN, "orcargo rollback --env production"]
    );

    // A later backup holds the lock, so the update is over.
    let backup = r#"{"event":"backup_started","time":1100,"by":null}"#.to_owned();
    let lines = [open.to_vec(), vec![backup]].concat();
    let timeline = of(told(&lines, Lock::Held), &[]);
    assert_eq!(
        short(&timeline),
        [
            (None, Kind::Backup, Ending::Running),
            (None, Kind::Update, Ending::Interrupted)
        ]
    );
    // So is one that another update followed, whatever is known of the lock.
    let lines = [open.to_vec(), update(2_000, "succeeded")].concat();
    let timeline = of(told(&lines, Lock::Unknown), &[]);
    assert_eq!(timeline.entries[1].ending, Ending::Interrupted);
}

#[test]
fn a_deployment_that_works_from_here_offers_nothing_to_choose() {
    let mut runs = job(ONE, 4, 9_900, None, None);
    runs.running = true;
    let timeline = of(
        told(&update(1_000, "failed"), Lock::Unknown),
        &[runs.clone()],
    );
    let recovery = timeline.recovery.as_ref().unwrap();
    assert_eq!(recovery.settled, None);
    assert_eq!(commands(&timeline), [""; 0]);
    // One that still waits for its yes has not begun.
    runs.followed.stages.truncate(2);
    let timeline = of(told(&update(1_000, "failed"), Lock::Free), &[runs]);
    assert_eq!(commands(&timeline).len(), 3);
}

#[test]
fn a_failed_first_start_can_only_be_tried_again() {
    let mut lines = [
        started(1_000, "install", "1.2.0", "1.2.0", "null"),
        finished(1_020, "failed", "no space"),
    ];
    let timeline = of(told(&lines, Lock::Free), &[]);
    let recovery = timeline.recovery.as_ref().unwrap();
    assert_eq!(recovery.settled, Some(false));
    assert_eq!(recovery.active, None);
    // A first start makes the database, so nothing says that it did not change.
    assert_eq!(recovery.database, Database::Unknown);
    assert_eq!(recovery.options.len(), 1);
    let option = &recovery.options[0];
    assert_eq!(option.kind, Way::RetryInstall);
    assert_eq!(option.command, "orcargo install 1.2.0 --env production");
    assert_eq!(option.runs_on, Place::Server);
    assert_eq!(option.address.as_deref(), Some("shop-production"));
    assert_eq!(option.folder.as_deref(), Some("/srv/shop"));
    assert_eq!(timeline.entries[0].from, None);
    assert_eq!(timeline.exit_code(), 1);

    // One that a laptop sent is tried again from the laptop, which has the files.
    lines[0] = numbered(&lines[0], ONE);
    let timeline = of(told(&lines, Lock::Free), &[]);
    let option = &timeline.recovery.as_ref().unwrap().options[0];
    let command = "orcargo deploy 1.2.0 --first --env production";
    assert_eq!(option.command, command);
    assert_eq!((option.runs_on, &option.address), (Place::Laptop, &None));
    assert_eq!(option.folder.as_deref(), Some("/home/ann/shop"));
}

#[test]
fn after_a_failed_migration_a_person_chooses_and_reads_what_is_lost() {
    let timeline = of(told(&update(1_000, "failed"), Lock::Free), &[]);
    let recovery = timeline.recovery.as_ref().unwrap();
    assert_eq!(recovery.settled, Some(false));
    assert_eq!(recovery.database, Database::MayHaveChanged);
    assert_eq!(recovery.restore_point, Some(1_010));
    assert_eq!(commands(&timeline), [AGAIN, KEEP, RESTORE]);
    let lost: Vec<_> = recovery.options.iter().map(|one| one.loses_since).collect();
    assert_eq!(lost, [None, None, Some(1_010)]);
    assert!(recovery.options[2].note.contains(&utc(1_010)));
    assert_eq!(timeline.exit_code(), 1);

    // Without steps for the database that choice is not offered.
    let mut stack = stack();
    stack.settings.rollback.restore_database.clear();
    let failed = told(&sent(ONE, 1_000, "failed"), Lock::Free);
    let timeline = Timeline::of(failed, &[], &stack, NOW);
    let again = "orcargo deploy 1.2.0 --env production";
    assert_eq!(commands(&timeline), [again, KEEP]);
}

#[test]
fn a_failed_attempt_and_a_version_that_runs_are_two_facts() {
    let lines = [
        started(1_000, "update", "1.1.0", "1.2.0", "null"),
        finished(1_020, "restored", "the image is not there"),
    ];
    let timeline = of(told(&lines, Lock::Free), &[]);
    assert_eq!(timeline.entries[0].ending, Ending::Restored);
    assert_eq!(timeline.entries[0].database, Database::Unchanged);
    let recovery = timeline.recovery.as_ref().unwrap();
    assert_eq!(recovery.active.as_deref(), Some("1.1.0"));
    assert_eq!(recovery.settled, Some(true));
    assert_eq!(commands(&timeline), [AGAIN]);
}

#[test]
fn a_rollback_ends_the_choice_and_one_that_failed_goes_on() {
    let back = |ending| {
        let mut lines = update(1_000, "failed");
        lines.push(started(1_100, "rollback", "1.2.0", "1.1.0", "1010"));
        lines.push(finished(1_120, ending, ""));
        of(told(&lines, Lock::Free), &[])
    };
    let done = back("succeeded");
    let recovery = done.recovery.as_ref().unwrap();
    assert_eq!(recovery.active.as_deref(), Some("1.1.0"));
    assert_eq!(
        (recovery.settled, recovery.restore_point),
        (Some(true), None)
    );
    assert_eq!(commands(&done), [""; 0]);
    let failed = back("failed");
    let recovery = failed.recovery.as_ref().unwrap();
    assert_eq!(
        (recovery.settled, recovery.restore_point),
        (Some(false), Some(1_010))
    );
    assert_eq!(commands(&failed), [KEEP, RESTORE]);
    assert!(recovery.options[0].note.contains("Start 1.1.0"));
}

#[test]
fn a_restore_without_a_good_end_is_not_settled_until_one_has() {
    let begun = |at: u64| {
        format!(
            r#"{{"event":"restore_started","time":{at},"backup":"a.sql","made":1015,"version":"1.2.0","kept":null}}"#
        )
    };
    let ended = |at: u64, good: bool| {
        format!(r#"{{"event":"restore_finished","time":{at},"succeeded":{good},"message":""}}"#)
    };
    let mut lines = update(1_000, "succeeded");
    lines.extend([begun(1_100), ended(1_110, false)]);
    let failed = of(told(&lines, Lock::Free), &[]);
    assert_eq!(short(&failed)[0], (None, Kind::Restore, Ending::Failed));
    let recovery = failed.recovery.as_ref().unwrap();
    assert_eq!((recovery.settled, &recovery.active), (Some(false), &None));
    assert_eq!(recovery.options[0].kind, Way::Restore);
    assert!(recovery.options[0].command.starts_with("orcargo backups"));

    lines.extend([begun(1_200), ended(1_220, true)]);
    let done = of(told(&lines, Lock::Free), &[]);
    let recovery = done.recovery.as_ref().unwrap();
    assert_eq!(recovery.settled, Some(true));
    assert_eq!(recovery.active.as_deref(), Some("1.2.0"));
    assert!(recovery.options.iter().all(|way| way.kind != Way::Restore));
}

#[test]
fn a_backup_or_drill_is_only_told_when_somebody_knows_of_it() {
    let facts = |lines: &[&str], found| {
        let lines: Vec<_> = lines.iter().map(|line| (*line).to_owned()).collect();
        let mut told = told(&lines, Lock::Free);
        if let Told::History { backed_up, .. } = &mut told {
            *backed_up = found;
        }
        let recovery = of(told, &[]).recovery.unwrap();
        (recovery.backup, recovery.drill)
    };
    let (backup, drill) = facts(&[], None);
    assert_eq!((backup.configured, backup.last), (Some(true), None));
    assert_eq!((drill.last, drill.succeeded), (None, None));
    let begun = r#"{"event":"drill_started","time":50,"by":null}"#;
    let (_, drill) = facts(&[begun], None);
    assert_eq!((drill.last, drill.succeeded), (Some(50), None));
    let lines = [
        begun,
        r#"{"event":"drill_finished","time":60,"succeeded":false}"#,
        r#"{"event":"backup_started","time":70,"by":null}"#,
        r#"{"event":"backup_finished","time":80,"succeeded":false}"#,
    ];
    let (backup, drill) = facts(&lines, None);
    assert_eq!((drill.last, drill.succeeded), (Some(60), Some(false)));
    assert_eq!((backup.last, backup.succeeded), (Some(80), Some(false)));
    // The later one counts: a failed try after the backup that can be found, or that backup.
    let (backup, _) = facts(&lines, Some(75));
    assert_eq!((backup.last, backup.succeeded), (Some(80), Some(false)));
    let (backup, _) = facts(&lines, Some(90));
    assert_eq!((backup.last, backup.succeeded), (Some(90), Some(true)));
}

fn answered(stdout: &str, stderr: &str) -> Told {
    let output = Output {
        success: true,
        stdout: stdout.to_owned(),
        stderr: stderr.to_owned(),
    };
    Told::from(&output, &Settings::default())
}

#[test]
fn the_answer_of_each_age_of_server_is_told_apart() {
    // The first one that could, without backups, drills and numbers.
    let old = r#"{"attempts":[{"kind":"update","from":"1.0","to":"1.1","started":5,"first":5,"before":null,"finished":9,"ending":"succeeded","message":""}]}"#;
    let lock_of = |stderr| match answered(old, stderr) {
        Told::History {
            history,
            unread,
            lock,
            ..
        } => {
            assert_eq!((history.attempts.len(), unread), (1, 0));
            lock
        }
        other => panic!("{other:?}"),
    };
    assert_eq!(
        lock_of("a banner\norcargo-lock free\norcargo-lock free\n"),
        Lock::Free
    );
    // A change that began while the history was read counts.
    assert_eq!(
        lock_of("orcargo-lock free\norcargo-lock held\n"),
        Lock::Held
    );
    assert_eq!(lock_of("orcargo-lock free\n"), Lock::Unknown);
    assert_eq!(lock_of("a banner\n"), Lock::Unknown);

    let newer = r#"{"attempts":[{"kind":"teleport"}],"moons":[1]}"#;
    let timeline = of(answered(newer, ""), &[]);
    assert_eq!(timeline.server, Source::Read);
    assert!(timeline
        .reason
        .as_deref()
        .unwrap()
        .contains("1 entry of the server's history was"));
    assert!(timeline.recovery.is_none());
    assert_eq!(timeline.exit_code(), 2);

    let command = "error: unrecognized subcommand 'history'\n";
    assert!(matches!(answered("", command), Told::TooOld(_)));
    let Told::Unreachable(why) = answered("", "orcargo-lock free\nConnection refused\n") else {
        panic!("read")
    };
    assert_eq!(why, "Connection refused");
}

#[test]
fn the_text_fits_a_terminal_and_has_colour_only_when_asked() {
    let mut lines = sent(ONE, 1_000, "failed");
    lines[2] = finished(
        1_020,
        "failed",
        &"the \\u001b[31mmigration broke off ".repeat(9),
    );
    let jobs = [job(ONE, 7, 998, Some(1_030), Some(LOST))];
    let timeline = of(told(&lines, Lock::Free), &jobs);
    let plain = timeline.text(&stack(), false);
    assert!(!plain.contains('\u{1b}'), "{plain}");
    for line in plain.lines() {
        assert!(line.chars().count() <= WIDTH, "{line}");
    }
    for part in [
        "deployment 7, by ann.",
        RESTORE,
        "no record; one may be older",
        "On shop-production, in /srv/shop.",
        "On this machine, in /home/ann/shop.",
    ] {
        assert!(plain.contains(part), "{plain}");
    }
    assert!(timeline.text(&stack(), true).contains("\u{1b}[1;31mFAIL"));
}

/// The example of `docs/api.md`.
#[test]
fn the_page_of_the_api_shows_this_timeline() {
    let doc = include_str!("../../docs/api.md");
    let (_, section) = doc.split_once("### `POST workspace/timeline`").unwrap();
    let (_, answer) = section.split_once("```json answer\n").unwrap();
    let (answer, _) = answer.split_once("```").unwrap();
    let shown: Value = serde_json::from_str(answer).unwrap();
    let mut lines = sent(ONE, 1_799_990_000, "failed");
    lines[2] = finished(1_799_990_090, "failed", "the migration failed");
    lines.extend([
        r#"{"event":"drill_started","time":1799900000,"by":null}"#.to_owned(),
        r#"{"event":"drill_finished","time":1799900060,"succeeded":true}"#.to_owned(),
    ]);
    let jobs = [job(ONE, 12, 1_799_989_996, Some(1_799_990_040), Some(LOST))];
    let mut told = told(&lines, Lock::Free);
    if let Told::History { backed_up, .. } = &mut told {
        *backed_up = Some(1_799_990_005);
    }
    let timeline = of(told, &jobs);
    let came = serde_json::to_value(&timeline).unwrap();
    assert_eq!(came, shown, "{came:#}\n{}", timeline.text(&stack(), false));
}
