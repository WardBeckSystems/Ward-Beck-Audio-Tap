// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the CONSOLES database (consoles.rs): the names, two editors, older pages, and saves that are cut off.

use super::*;
use std::sync::Barrier;
use wbs_plugin::rewindle::{as_client, Who};

/// Set in the child process of `a_killed_save_leaves_a_whole_console`: it saves until it is killed.
const SAVE_FOR_EVER: &str = "WBS_TEST_SAVE_CONSOLES_FOR_EVER";

/// Keeps the state folder in its place for the length of a test.
fn folder_stays() -> std::sync::RwLockReadGuard<'static, ()> {
    crate::STATE_FOLDER.read().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Posts `body` as the window `who`; gives the status and the answer.
fn post_as(who: &str, body: Value) -> (u16, Value) {
    match as_client(Who::named(who), || post(body.as_object().unwrap())) {
        Ok(Reply::Json(status, answer)) => (status, serde_json::from_slice(&answer).unwrap()),
        Ok(_) => panic!("not JSON (JavaScript Object Notation)"),
        Err(error) => (500, json!({"error": error})),
    }
}

/// Saves `{"mark": mark}` on `revision`.
fn save(who: &str, name: &str, mark: &str, revision: Value) -> (u16, Value) {
    post_as(who, json!({"name": name, "console": {"mark": mark}, "revision": revision}))
}

/// Gives the mark of the saved console.
fn mark(name: &str) -> String {
    get(&format!("name={name}")).unwrap()["console"]["mark"].as_str().unwrap().to_string()
}

#[test]
fn a_name_stays_in_the_folder() {
    assert_eq!(clean("  my console/../x "), Some("MY CONSOLE..X".into()));
    assert_eq!(clean("../../etc"), Some("..ETC".trim_start_matches('.').into()));
    assert_eq!(clean(" / "), None);
    assert_eq!(clean(&"A".repeat(40)).unwrap().len(), NAME_MAXIMUM_CHARACTERS);
}

#[test]
fn two_editors_lose_no_change() {
    let _folder = folder_stays();
    let (_, first) = save("editor one", "TWO", "start", Value::Null);
    let opened = get("name=TWO").unwrap();
    assert_eq!(opened["revision"], first["revision"], "the revision of the save is the one that a read gives");
    assert_eq!(save("editor one", "TWO", "one", opened["revision"].clone()).0, 200);

    let (status, refused) = save("editor two", "TWO", "two", opened["revision"].clone());
    assert_eq!(status, 409);
    assert_eq!(refused["newer"]["console"]["mark"], "one");
    assert_eq!(refused["newer"]["who"], "editor one");
    assert!(refused["newer"]["saved"].as_u64().unwrap() > 0);
    assert_eq!(mark("TWO"), "one", "a refused save writes nothing");

    assert_eq!(save("editor two", "TWO COPY", "two", Value::Null).0, 200, "keep both");
    assert_eq!(save("editor two", "TWO", "two", refused["newer"]["revision"].clone()).0, 200, "overwrite on purpose");
    assert_eq!((mark("TWO"), mark("TWO COPY")), ("two".into(), "two".into()));
}

#[test]
fn a_page_that_knows_no_save_does_not_replace_one() {
    let _folder = folder_stays();
    assert_eq!(save("one", "KNOWN", "one", Value::Null).0, 200);
    assert_eq!(save("two", "KNOWN", "two", Value::Null).0, 409);
    assert_eq!(save("two", "KNOWN", "two", json!(7)).0, 500, "a revision is a text");
    assert_eq!(mark("KNOWN"), "one");
}

#[test]
fn an_older_page_saves_as_before_and_a_newer_page_sees_it() {
    let _folder = folder_stays();
    let (_, first) = save("newer page", "OLDER PAGE", "newer", Value::Null);
    let (status, _) = post_as("older page", json!({"name": "OLDER PAGE", "console": {"mark": "older"}}));
    assert_eq!((status, mark("OLDER PAGE")), (200, "older".into()));
    let (status, refused) = save("newer page", "OLDER PAGE", "again", first["revision"].clone());
    assert_eq!((status, refused["newer"]["who"].as_str()), (409, Some("older page")));
}

#[test]
fn a_file_of_an_older_tap_has_a_revision_and_no_author() {
    let _folder = folder_stays();
    std::fs::create_dir_all(folder()).unwrap();
    std::fs::write(file("OLDER TAP"), r#"{"name": "OLDER TAP", "saved": 5, "console": {"mark": "old"}}"#).unwrap();
    let opened = get("name=OLDER+TAP").unwrap();
    assert!(opened["revision"].is_string() && opened.get("who").is_none());
    let (status, refused) = save("page", "OLDER TAP", "new", Value::Null);
    assert_eq!((status, refused["newer"]["saved"].as_u64(), refused["newer"].get("who")), (409, Some(5), None));
    assert_eq!(save("page", "OLDER TAP", "new", opened["revision"].clone()).0, 200);
}

#[test]
fn a_damaged_file_is_replaced_only_on_purpose() {
    let _folder = folder_stays();
    std::fs::create_dir_all(folder()).unwrap();
    std::fs::write(file("DAMAGED"), r#"{"name": "DAMA"#).unwrap();
    let (status, refused) = save("page", "DAMAGED", "new", Value::Null);
    assert_eq!((status, refused["newer"].get("console")), (409, None));
    assert_eq!(save("page", "DAMAGED", "new", refused["newer"]["revision"].clone()).0, 200);
    assert_eq!(mark("DAMAGED"), "new");
}

#[test]
fn a_removal_on_an_older_revision_is_refused() {
    let _folder = folder_stays();
    let (_, first) = save("one", "REMOVED", "one", Value::Null);
    let (_, second) = save("one", "REMOVED", "two", first["revision"].clone());
    let remove = |revision: &Value| post_as("two", json!({"name": "REMOVED", "delete": true, "revision": revision})).0;
    assert_eq!((remove(&first["revision"]), mark("REMOVED")), (409, "two".into()));
    assert_eq!(remove(&second["revision"]), 200);
    assert_eq!(save("one", "REMOVED", "again", second["revision"].clone()).0, 200, "a console that is gone has nothing to lose");
}

#[test]
fn of_saves_at_the_same_moment_one_wins() {
    let _folder = folder_stays();
    const EDITORS: usize = 8;
    let mut revision = save("start", "MOMENT", "start", Value::Null).1["revision"].clone();
    for round in 0..20 {
        let barrier = Barrier::new(EDITORS);
        let based_on = &revision;
        let answers: Vec<(String, u16, Value)> = std::thread::scope(|scope| {
            let editors: Vec<_> = (0..EDITORS).map(|editor| {
                let barrier = &barrier;
                scope.spawn(move || {
                    let mark = format!("{round} {editor}");
                    barrier.wait();
                    let (status, answer) = save(&mark, "MOMENT", &mark, based_on.clone());
                    (mark, status, answer)
                })
            }).collect();
            editors.into_iter().map(|editor| editor.join().unwrap()).collect()
        });
        let winners: Vec<_> = answers.iter().filter(|(_, status, _)| *status == 200).collect();
        assert_eq!(winners.len(), 1);
        assert_eq!(mark("MOMENT"), winners[0].0);
        assert!(answers.iter().filter(|(_, status, _)| *status == 409).all(|(_, _, answer)| answer["newer"]["who"] == winners[0].0.as_str()));
        revision = winners[0].2["revision"].clone();
    }
}

/// The writes to /dev/full fail with "no space left on device", as on a full disk.
#[cfg(target_os = "linux")]
#[test]
fn a_full_disk_leaves_the_old_console() {
    let _folder = folder_stays();
    let (_, first) = save("page", "FULL", "old", Value::Null);
    let temporary = folder().join(".FULL.tmp");
    std::os::unix::fs::symlink("/dev/full", &temporary).unwrap();
    let (status, answer) = save("page", "FULL", "new", first["revision"].clone());
    assert_eq!(status, 500);
    assert!(answer["error"].as_str().unwrap().contains("No space left"), "{answer}");
    assert_eq!(mark("FULL"), "old");
    assert!(std::fs::symlink_metadata(&temporary).is_err(), "the temporary file is gone");
    assert_eq!(save("page", "FULL", "new", first["revision"].clone()).0, 200, "with space again, the same save works");
}

#[test]
fn a_leftover_of_a_cut_off_save_is_not_a_console() {
    let _folder = folder_stays();
    let (_, first) = save("page", "LEFTOVER", "old", Value::Null);
    std::fs::write(folder().join(".LEFTOVER.tmp"), std::fs::read(file("LEFTOVER")).unwrap()).unwrap();
    let listed = get("").unwrap()["consoles"].as_array().unwrap().iter().filter(|console| console["name"] == "LEFTOVER").count();
    assert_eq!(listed, 1);
    assert_eq!(save("page", "LEFTOVER", "new", first["revision"].clone()).0, 200);
}

/// The child process: saves consoles of half a megabyte, each on the one before, until the parent kills it.
#[test]
fn saves_for_ever_in_the_child() {
    if std::env::var_os(SAVE_FOR_EVER).is_none() {
        return;
    }
    let mut revision = get("name=KILLED").map_or(Value::Null, |console| console["revision"].clone());
    for number in 0_u64.. {
        let (status, answer) = post_as("child", json!({"name": "KILLED", "console": {"number": number, "filling": number.to_string().repeat(100_000), "end": number}, "revision": revision}));
        assert_eq!(status, 200);
        revision = answer["revision"].clone();
    }
}

/// Kills a process in the middle of its saves, again and again: the console is whole each time.
#[test]
fn a_killed_save_leaves_a_whole_console() {
    let _folder = folder_stays();
    let place = folder().with_file_name("killed");
    let saved = place.join("consoles").join("KILLED.json");
    let mut cut_off = 0;
    for round in 0..20_u64 {
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "consoles::tests::saves_for_ever_in_the_child"])
            .env(SAVE_FOR_EVER, "1").env("WBS_LOG_FILE", place.join("tap.log"))
            .stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null())
            .spawn().unwrap();
        let begin = std::time::Instant::now();
        while !saved.exists() && begin.elapsed().as_secs() < 60 {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        std::thread::sleep(std::time::Duration::from_millis(40 + round * 7));
        assert!(child.try_wait().unwrap().is_none(), "the child saves until it is killed");
        child.kill().unwrap();
        child.wait().unwrap();
        cut_off += usize::from(place.join("consoles").join(".KILLED.tmp").exists());
        let console = record_of(&std::fs::read(&saved).unwrap()).expect("a whole file")["console"].clone();
        assert_eq!(console["number"], console["end"]);
        assert_eq!(console["filling"], console["number"].to_string().repeat(100_000));
    }
    println!("{cut_off} of 20 kills came between the start and the end of a write");
}

/// A console that an older version saved holds passwords in its Tap section and a token in its page section. The
/// cleaning takes them out of the file, keeps the rest, and finds nothing the second time.
#[test]
fn an_old_saved_console_loses_its_passwords() {
    let _folder = folder_stays();
    std::fs::create_dir_all(folder()).unwrap();
    let old = json!({"name": "OLD SECRETS", "saved": 1, "console": {
        "tap": {"files": {
            "telephone-accounts.json": {"passwords": ["line-one-word"]},
            "snmp.json": {"community": "house-community", "port": 1161},
            "codec.json": {"links": [{"name": "A", "tx": {"host": "codec.example", "password": "codec-word"}, "rx": {"url": "https://user:stream-word@radio.example/live"}}]},
            "router.json": {"outputs": [{"label": "AIR"}]},
        }},
        "browser": {"placements.github.token": "page-token", "wbs.theme": "dark"},
    }});
    std::fs::write(file("OLD SECRETS"), serde_json::to_vec_pretty(&old).unwrap()).unwrap();
    let clean_one = json!({"name": "NO SECRETS", "saved": 2, "console": {"tap": {"files": {"router.json": {"outputs": []}}}, "browser": {"wbs.theme": "dark"}}});
    let clean_contents = serde_json::to_vec_pretty(&clean_one).unwrap();
    std::fs::write(file("NO SECRETS"), &clean_contents).unwrap();

    assert!(clean_saved_secrets().contains(&"OLD SECRETS".to_string()));
    let text = std::fs::read_to_string(file("OLD SECRETS")).unwrap();
    for secret in ["line-one-word", "house-community", "codec-word", "stream-word", "page-token", "telephone-accounts.json"] {
        assert!(!text.contains(secret), "{secret} is still in the file");
    }
    let kept: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(kept["console"]["tap"]["files"]["router.json"]["outputs"][0]["label"], "AIR");
    assert_eq!(kept["console"]["tap"]["files"]["snmp.json"]["port"], 1161);
    assert_eq!(kept["console"]["tap"]["files"]["codec.json"]["links"][0]["tx"]["host"], "codec.example");
    assert_eq!(kept["console"]["browser"]["wbs.theme"], "dark");
    assert_eq!((kept["name"].as_str(), kept["saved"].as_u64()), (Some("OLD SECRETS"), Some(1)));
    assert_eq!(std::fs::read(file("NO SECRETS")).unwrap(), clean_contents, "a console with no password is not written again");
    assert!(!clean_saved_secrets().contains(&"OLD SECRETS".to_string()), "the second look finds nothing");
    let _ = std::fs::remove_file(file("OLD SECRETS"));
    let _ = std::fs::remove_file(file("NO SECRETS"));
}
