// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the database: the edits, the search, the migrations, a locked or a damaged file, and two writers.

use super::*;
use crate::types::DATA_TYPES;
use crate::{DataType, Error, Source};
use rusqlite::Connection;
use std::path::Path;
use std::time::Instant;

fn refusal(result: crate::Result<Value>) -> String {
    match result {
        Err(Error::Refused(reason)) => reason,
        other => panic!("{other:?}"),
    }
}

#[test]
fn an_edit_is_found_at_once_and_a_removed_value_is_not() {
    let folder = Folder::new("search");
    let (writer, reader) = (folder.store(), folder.store());
    writer.register_asset(TAKE).unwrap();
    let asset = writer.add(TAKE, "titles", &json!({"kind": "main", "texts": [{"language": "en", "text": "Winter concert"}, {"language": "fr-CA", "text": "Concert d’hiver à Montréal"}]}), &operator()).unwrap();
    // Another connection sees it: the edit is in the file.
    assert_eq!(found(&reader, "wint conc"), ["Winter concert"]);
    assert_eq!(found(&reader, "MONTREAL"), ["Concert d’hiver à Montréal"]);
    let in_language = |language: &str| reader.search(&Search { words: "concert".into(), language: Some(language.into()), ..Search::default() }).unwrap();
    assert_eq!(in_language("fr").len(), 1);
    assert_eq!(in_language("fr")[0].language.as_deref(), Some("fr-CA"));
    assert_eq!(in_language("f").len(), 0);
    let entry = asset["entries"]["titles"][0]["entry_id"].as_i64().unwrap();
    let asset = writer.change(TAKE, entry, &main_title("en", "Summer concert"), &operator()).unwrap();
    assert_eq!(asset["entries"]["titles"][0]["entry_id"], entry);
    assert!(found(&reader, "winter").is_empty() && found(&reader, "montreal").is_empty());
    assert_eq!(found(&reader, "summer"), ["Summer concert"]);
    writer.remove(TAKE, entry, &operator()).unwrap();
    assert!(found(&reader, "summer").is_empty());
    let left: i64 = writer.connection().query_row("SELECT (SELECT count(*) FROM title) + (SELECT count(*) FROM entry_text) + (SELECT count(*) FROM search_line)", [], |row| row.get(0)).unwrap();
    assert_eq!(left, 0);
    writer.connection().execute("INSERT INTO search_index(search_index) VALUES ('integrity-check')", []).unwrap();
}

#[test]
fn the_words_of_a_search_are_never_operators() {
    let folder = Folder::new("operators");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    store.add(TAKE, "titles", &main_title("en", "Black AND \"white\""), &operator()).unwrap();
    for words in ["black AND white", "\"white\"", "\"", "content:black", "black*", "( black", "NOT", "-"] {
        // No words that make sense is a refusal; everything else is an answer.
        let result = store.search(&Search { words: words.into(), ..Search::default() });
        assert!(matches!(result, Ok(_) | Err(Error::Refused(_))), "{words}: {result:?}");
    }
    assert_eq!(found(&store, "black AND white").len(), 1);
    assert!(matches!(store.search(&Search::default()), Err(Error::Refused(_))));
}

#[test]
fn every_value_has_its_source_and_what_is_not_declared_is_absent() {
    let folder = Folder::new("source");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    let edit = Edit::by_system(Source { kind: "file".into(), name: None, reference: Some("bext Description".into()) });
    store.add(TAKE, "titles", &main_title("en", "One"), &edit).unwrap();
    let asset = store.add(TAKE, "titles", &json!({"kind": "main", "texts": [{"text": "Two"}]}), &operator()).unwrap();
    let titles = &asset["entries"]["titles"];
    assert_eq!(titles[0]["source"], json!({"kind": "file", "reference": "bext Description"}));
    assert_eq!(titles[1]["source"], json!({"kind": "operator"}));
    assert_eq!(titles[1]["value"], json!({"kind": "main", "texts": [{"text": "Two"}]}));
    assert_eq!(asset["audio_sha256"], Value::Null);
    let guessed = Edit::by_system(Source::of("guess"));
    assert!(refusal(store.add(TAKE, "titles", &main_title("en", "Three"), &guessed)).contains("kind is one of"));
    assert!(refusal(store.add(TAKE, "titles", &main_title("en", "One"), &operator())).contains("already"));
}

#[test]
fn a_wrong_request_changes_nothing() {
    let folder = Folder::new("wrong");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    let before = store.add(TAKE, "titles", &main_title("en", "One"), &operator()).unwrap();
    let entry = before["entries"]["titles"][0]["entry_id"].as_i64().unwrap();
    assert!(refusal(store.add(TAKE, "shoes", &json!({}), &operator())).contains("titles"));
    assert!(refusal(store.change(TAKE, entry, &json!({"kind": "main", "texts": []}), &operator())).contains("needs a text"));
    assert!(refusal(store.add("not-a-uuid", "titles", &main_title("en", "One"), &operator())).contains("UUID"));
    assert!(matches!(store.add(EXPORT, "titles", &main_title("en", "One"), &operator()), Err(Error::NotFound(_))));
    assert!(matches!(store.remove(TAKE, entry + 1, &operator()), Err(Error::NotFound(_))));
    // An entry of one asset cannot be changed through another.
    store.register_asset(EXPORT).unwrap();
    assert!(matches!(store.remove(EXPORT, entry, &operator()), Err(Error::NotFound(_))));
    assert_eq!(store.asset(TAKE).unwrap(), before);
}

#[test]
fn the_names_of_the_data_types_are_their_own() {
    let mut names: Vec<_> = DATA_TYPES.iter().map(|data_type| data_type.name).collect();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), DATA_TYPES.len());
    assert!(!["core", "exchange", "history", "inheritance", "storage_tiers", "sidecars", "stacks"].iter().any(|name| names.contains(name)), "these are the names of other migrations");
    // The states and holds of an asset (#153) go into no document, and EBUCore has no element for a tempo or a key.
    assert!(DATA_TYPES.iter().all(|data_type| !data_type.migrations.is_empty() && (!data_type.elements.is_empty() || ["lifecycle", "holds", "music"].contains(&data_type.name))));
}

// ── migrations ───────────────────────────────────────────────────────────────────────────────────────────────────────

/// Gives the titles alone, as the program was before it had identifiers, with these migrations.
fn titles_with(migrations: &'static [&'static str]) -> [DataType; 1] {
    [DataType { migrations, ..DataType::of::<crate::types::titles::Title>() }]
}

fn tables(store: &Store) -> Vec<String> {
    let connection = store.connection();
    let mut statement = connection.prepare("SELECT name FROM sqlite_schema WHERE type = 'table' ORDER BY name").unwrap();
    let names = statement.query_map([], |row| row.get(0)).unwrap().map(Result::unwrap).collect();
    names
}

#[test]
fn an_empty_database_gets_every_table_and_opens_again_without_a_write() {
    let folder = Folder::new("empty");
    // A file with nothing in it is as good as none.
    std::fs::write(folder.database(), b"").unwrap();
    let store = folder.store();
    assert!(["asset", "entry", "title", "identifier", "migration"].iter().all(|name| tables(&store).contains(&name.to_string())));
    let changes = |store: &Store| store.connection().query_row("PRAGMA schema_version", [], |row| row.get::<_, i64>(0)).unwrap();
    let before = changes(&store);
    drop(store);
    let store = folder.store();
    assert_eq!(changes(&store), before);
    let ran: i64 = store.connection().query_row("SELECT count(*) FROM migration", [], |row| row.get(0)).unwrap();
    assert_eq!(ran as usize, 7 + DATA_TYPES.iter().map(|data_type| data_type.migrations.len()).sum::<usize>());
}

/// Puts a title on `TAKE` by its own statements: the older program did not know the tables that an edit of today asks.
fn put_old_title(database: &Path) {
    let connection = Connection::open(database).unwrap();
    connection.execute_batch(&format!(
        "INSERT INTO value_source VALUES (1, 'operator', NULL, NULL);
         INSERT INTO entry VALUES (1, '{TAKE}', 'titles', 1, 1, '2026-01-01T00:00:00.000Z');
         INSERT INTO title (entry_id, kind) VALUES (1, 'main');
         INSERT INTO entry_text VALUES (1, 'title', 0, 'en', 'An old title');
         INSERT INTO search_line VALUES (1, 1, 'en', 'An old title');"
    )).unwrap();
}

#[test]
fn an_older_database_gets_the_new_data_type_and_keeps_its_values() {
    let folder = Folder::new("older");
    let older = Store::open_with(&folder.database(), &DATA_TYPES[..1]).unwrap();
    assert!(!tables(&older).contains(&"identifier".to_string()));
    older.register_asset(TAKE).unwrap();
    drop(older);
    put_old_title(&folder.database());
    let store = folder.store();
    assert_eq!(found(&store, "old"), ["An old title"]);
    let asset = store.add(TAKE, "identifiers", &json!({"value": "CA-ABC-26-00001", "scheme": {"label": "ISRC"}}), &operator()).unwrap();
    assert_eq!(asset["entries"]["titles"][0]["value"], main_title("en", "An old title"));
    assert_eq!(asset["entries"]["identifiers"][1]["value"]["value"], "CA-ABC-26-00001");
}

/// Before the tables of a database with values change, the catalogue copies it (WardBeckSystems/WBSps.ca-Site-building-tools#140).
#[test]
fn a_database_is_copied_before_a_migration_and_the_copy_is_the_older_database() {
    use crate::migrations::{copies_of, COPY_MARK, KEPT_COPIES};
    let folder = Folder::new("copied");
    let older = Store::open_with(&folder.database(), &DATA_TYPES[..1]).unwrap();
    older.register_asset(TAKE).unwrap();
    drop(older);
    put_old_title(&folder.database());
    assert!(copies_of(&folder.database()).is_empty(), "a new database has nothing to lose, and gets no copy");
    // The same program again: nothing is missing, so nothing is copied.
    drop(Store::open_with(&folder.database(), &DATA_TYPES[..1]).unwrap());
    assert!(copies_of(&folder.database()).is_empty());
    let store = folder.store();
    let copies = copies_of(&folder.database());
    assert_eq!(copies.len(), 1, "{copies:?}");
    assert!(copies[0].file_name().unwrap().to_string_lossy().starts_with(&format!("catalogue.sqlite{COPY_MARK}")));
    // The copy opens with the older program, has the value, and does not have the new tables.
    let copy = Store::open_with(&copies[0], &DATA_TYPES[..1]).unwrap();
    assert_eq!(found(&copy, "old"), ["An old title"]);
    assert!(!tables(&copy).contains(&"identifier".to_string()) && tables(&store).contains(&"identifier".to_string()));
    drop(copy);
    assert_eq!(found(&store, "old"), ["An old title"]);
    drop(store);
    drop(folder.store());
    assert_eq!(copies_of(&folder.database()).len(), 1, "an open that migrates nothing copies nothing");
    // A copy that cannot be made stops the migration, and the database stays as it was. Here the name of the copy is longer
    // than a file system takes.
    let blocked = Folder::new("copy-refused");
    let long = blocked.0.join(format!("{}.sqlite", "c".repeat(230)));
    drop(Store::open_with(&long, &DATA_TYPES[..1]).unwrap());
    let refused = Store::open(&long).err().map(|error| error.to_string()).unwrap_or_default();
    assert!(refused.contains("no copy of the database could be made"), "{refused}");
    assert!(!tables(&Store::open_with(&long, &DATA_TYPES[..1]).unwrap()).contains(&"identifier".to_string()), "nothing was migrated");
    // Only the newest copies stay.
    let many = Folder::new("many-copies");
    drop(Store::open_with(&many.database(), &DATA_TYPES[..1]).unwrap());
    for number in 0..KEPT_COPIES + 2 {
        std::fs::write(many.0.join(format!("catalogue.sqlite{COPY_MARK}2020010{number}T000000Z-1")), b"old").unwrap();
    }
    drop(many.store());
    let left = copies_of(&many.database());
    assert_eq!(left.len(), KEPT_COPIES);
    assert!(left.last().unwrap().metadata().unwrap().len() > 3 && !many.0.join(format!("catalogue.sqlite{COPY_MARK}20200100T000000Z-1")).exists(), "the newest is the real one, the oldest went");
}

#[test]
fn a_second_migration_of_a_data_type_runs_once_and_a_failed_one_leaves_the_database_as_it_was() {
    const FIRST: &str = "CREATE TABLE title (entry_id INTEGER PRIMARY KEY, kind TEXT);";
    let folder = Folder::new("second");
    drop(Store::open_with(&folder.database(), &titles_with(&[FIRST])).unwrap());
    let failed = Store::open_with(&folder.database(), &titles_with(&[FIRST, "ALTER TABLE title ADD COLUMN mood TEXT; ALTER TABLE nowhere ADD COLUMN mood TEXT;"]));
    assert!(matches!(failed, Err(Error::Storage(reason)) if reason.starts_with("migration titles 2")));
    let columns = |store: &Store| store.connection().query_row("SELECT count(*) FROM pragma_table_info('title')", [], |row| row.get::<_, i64>(0)).unwrap();
    let store = Store::open_with(&folder.database(), &titles_with(&[FIRST])).unwrap();
    assert_eq!(columns(&store), 2, "the first half of the failed migration is gone too");
    drop(store);
    for _ in 0..2 {
        let store = Store::open_with(&folder.database(), &titles_with(&[FIRST, "ALTER TABLE title ADD COLUMN mood TEXT;"])).unwrap();
        assert_eq!(columns(&store), 3);
    }
    // The program of before does not write to what it does not know.
    assert!(matches!(Store::open_with(&folder.database(), &titles_with(&[FIRST])), Err(Error::Newer(_))));
}

#[test]
fn a_migration_that_was_changed_after_it_ran_is_refused_but_not_for_its_line_ends() {
    let folder = Folder::new("changed-migration");
    drop(Store::open_with(&folder.database(), &titles_with(&["CREATE TABLE title (\nentry_id INTEGER);"])).unwrap());
    drop(Store::open_with(&folder.database(), &titles_with(&["CREATE TABLE title (\r\nentry_id INTEGER);"])).unwrap());
    let changed = Store::open_with(&folder.database(), &titles_with(&["CREATE TABLE title (\nentry_id TEXT);"]));
    assert!(matches!(changed, Err(Error::Storage(reason)) if reason.contains("was changed after it ran")));
}

// ── a locked and a damaged database ──────────────────────────────────────────────────────────────────────────────────

#[test]
fn a_locked_database_is_told_after_a_wait_and_can_still_be_read() {
    let folder = Folder::new("locked");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    let other = Connection::open(folder.database()).unwrap();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    let started = Instant::now();
    assert_eq!(store.add(TAKE, "titles", &main_title("en", "One"), &operator()).unwrap_err(), Error::Busy);
    assert!(started.elapsed().as_millis() >= 300, "it waited");
    assert_eq!(store.asset(TAKE).unwrap()["revision"], 0);
    // Opening it needs no writer when no migration is missing.
    assert!(Store::open(&folder.database()).is_ok());
    other.execute_batch("COMMIT").unwrap();
    assert_eq!(store.add(TAKE, "titles", &main_title("en", "One"), &operator()).unwrap()["revision"], 1);
}

#[test]
fn a_new_database_that_another_program_locks_is_told() {
    let folder = Folder::new("locked-new");
    let other = Connection::open(folder.database()).unwrap();
    other.execute_batch("BEGIN EXCLUSIVE").unwrap();
    assert!(matches!(Store::open(&folder.database()), Err(Error::Busy)));
    other.execute_batch("COMMIT").unwrap();
    assert!(Store::open(&folder.database()).is_ok());
}

#[test]
fn a_damaged_or_foreign_file_is_told_and_stays_as_it_is() {
    let folder = Folder::new("damaged");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    for number in 0..200 {
        store.add(TAKE, "titles", &main_title("en", &format!("Title {number}")), &operator()).unwrap();
    }
    drop(store);
    let good = std::fs::read(folder.database()).unwrap();
    let mut torn = good.clone();
    let middle = torn.len() / 2;
    torn[middle..middle + 8192].fill(0xA5);
    let mut cut = good.clone();
    cut.truncate(good.len() / 2);
    for (what, bytes) in [("text", b"this is not a database, it is a letter of one hundred and more bytes that somebody put in the wrong place".to_vec()), ("torn", torn), ("cut", cut)] {
        let path = folder.0.join(format!("{what}.sqlite"));
        std::fs::write(&path, &bytes).unwrap();
        let result = Store::open(&path);
        assert!(matches!(result, Err(Error::Damaged(_))), "{what}: {:?}", result.err());
        assert_eq!(std::fs::read(&path).unwrap(), bytes, "{what}");
    }
    let foreign = folder.0.join("foreign.sqlite");
    Connection::open(&foreign).unwrap().execute_batch("CREATE TABLE asset (name TEXT)").unwrap();
    assert!(matches!(Store::open(&foreign), Err(Error::Damaged(reason)) if reason.contains("another program")));
    assert!(Store::open(&folder.database()).is_ok());
}

// ── two writers ──────────────────────────────────────────────────────────────────────────────────────────────────────

/// Adds `count` titles that start with `name` through a store of its own.
fn write_titles(path: &Path, name: &str, count: usize) {
    let store = Store::open(path).unwrap();
    for number in 0..count {
        // The wait of the tests is short, so a full queue of writers can give Busy: then the caller tries again.
        loop {
            match store.add(TAKE, "titles", &main_title("en", &format!("{name} {number}")), &operator()) {
                Ok(_) => break,
                Err(Error::Busy) => {}
                Err(error) => panic!("{error}"),
            }
        }
    }
}

#[test]
fn two_writers_in_one_program_lose_nothing() {
    let folder = Folder::new("two-threads");
    folder.store().register_asset(TAKE).unwrap();
    let path = folder.database();
    std::thread::scope(|scope| {
        scope.spawn(|| write_titles(&path, "left", 40));
        scope.spawn(|| write_titles(&path, "right", 40));
    });
    check_two_writers(&folder, 40);
}

fn check_two_writers(folder: &Folder, count: usize) {
    let store = folder.store();
    let asset = store.asset(TAKE).unwrap();
    assert_eq!(asset["revision"], 2 * count);
    let titles = asset["entries"]["titles"].as_array().unwrap();
    assert_eq!(titles.len(), 2 * count);
    let positions: i64 = store.connection().query_row("SELECT count(DISTINCT position) FROM entry", [], |row| row.get(0)).unwrap();
    assert_eq!(positions as usize, 2 * count);
    assert_eq!((found(&store, "left").len(), found(&store, "right").len()), (count, count));
}

/// Not a test by itself: the other program of `two_programs_lose_nothing`.
#[test]
fn the_other_program() {
    if let Some(path) = std::env::var_os("CATALOGUE_OF_THE_TEST") {
        write_titles(Path::new(&path), &std::env::var("NAME_OF_THE_TEST").unwrap(), 25);
    }
}

#[test]
fn two_programs_lose_nothing() {
    let folder = Folder::new("two-programs");
    // Neither the file nor its tables are there yet: both programs make them at the same time.
    let start = |name: &str| {
        std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "tests::database::the_other_program"])
            .env("CATALOGUE_OF_THE_TEST", folder.database())
            .env("NAME_OF_THE_TEST", name)
            .output()
            .unwrap()
    };
    folder.store().register_asset(TAKE).unwrap();
    let (left, right) = std::thread::scope(|scope| {
        let left = scope.spawn(|| start("left"));
        (start("right"), left.join().unwrap())
    });
    for output in [left, right] {
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stdout));
    }
    check_two_writers(&folder, 25);
}

#[test]
fn many_programs_can_make_the_database_at_the_same_time() {
    let folder = Folder::new("made-together");
    let path = folder.database();
    std::thread::scope(|scope| {
        for _ in 0..6 {
            scope.spawn(|| loop {
                match Store::open(&path) {
                    Ok(store) => break drop(store.register_asset(TAKE)),
                    Err(Error::Busy) => {}
                    Err(error) => panic!("{error}"),
                }
            });
        }
    });
    assert_eq!(folder.store().counts().unwrap()["assets"], 1);
}

#[test]
fn an_edit_on_an_old_state_is_a_conflict() {
    let folder = Folder::new("conflict");
    let (one, two) = (folder.store(), folder.store());
    one.register_asset(TAKE).unwrap();
    let edit = Edit { revision: Some(0), ..operator() };
    one.add(TAKE, "titles", &main_title("en", "First"), &edit).unwrap();
    assert!(matches!(two.add(TAKE, "titles", &main_title("en", "Second"), &edit), Err(Error::Conflict(_))));
    let asset = two.add(TAKE, "titles", &main_title("en", "Second"), &Edit { revision: Some(1), ..operator() }).unwrap();
    assert_eq!(asset["entries"]["titles"].as_array().unwrap().len(), 2);
}
