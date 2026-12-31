// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
use super::*;
use crate::sound_categories::CategoryList;
use crate::tests::{main_title, operator, write_wave, Folder, EXPORT, TAKE};
use crate::types::music::{HeardKey, HeardMusic, HeardTempo};
use crate::{Edit, Error};
use serde_json::json;

const THIRD: &str = "019b7212-0000-7000-8000-000000000003";

/// Gives the UUIDs (Universally Unique Identifiers) that the question finds, the best first.
fn found(store: &Store, query: &TakeQuery) -> Vec<String> {
    store.find_takes(query).unwrap().takes.into_iter().map(|take| take.uuid).collect()
}

fn add(store: &Store, uuid: &str, data_type: &str, value: Value) {
    store.add(uuid, data_type, &value, &operator()).unwrap();
}

fn heard(tempo: f64, note: usize, confidence: f64) -> std::result::Result<HeardMusic, String> {
    Ok(HeardMusic { seconds: 60.0, is_whole: true, tempo: Ok(HeardTempo { beats_per_minute: tempo, confidence }), key: Ok(HeardKey { note, mode: Mode::Minor, confidence }) })
}

fn three_takes(folder: &Folder) -> Store {
    let store = folder.store();
    [TAKE, EXPORT, THIRD].iter().for_each(|uuid| drop(store.register_asset(uuid).unwrap()));
    store
}

/// The "Done when" of the issue: a question with every part gives ranked takes, why each one is there, and what to listen to.
#[test]
fn a_question_gives_ranked_takes_with_their_reasons_and_their_samples() {
    let folder = Folder::new("takes");
    let store = folder.store();
    let path = folder.0.join("take.wav");
    // 24 bits, one channel: 1000 samples.
    write_wave(&path, TAKE, None, &[0; 3000], &[]);
    store.register_file(&path).unwrap();
    store.register_asset(EXPORT).unwrap();
    for (uuid, title, tempo) in [(TAKE, "Winter song", 120.0), (EXPORT, "A very long title about a song in the winter of the year", 122.0)] {
        add(&store, uuid, "titles", main_title("en", title));
        add(&store, uuid, "music", json!({"tempo": tempo, "key": {"tonic": "F#", "mode": "minor"}}));
        add(&store, uuid, "identifiers", json!({"value": "CA-X12-26-00001", "scheme": {"label": "ISRC"}}));
        add(&store, uuid, "types", json!({"kind": "genre", "term": {"label": "Music", "link": "https://terms.example/genre#3.6"}}));
        add(&store, uuid, "dates", json!({"kind": "produced", "dates": {"date": "2026-12-30"}}));
    }
    let query = TakeQuery {
        words: Some("winter song".into()),
        category: Some("music".into()),
        tempo: Some(120.0),
        key: Some("Gbm".into()),
        code: Some("cax12 26 00001".into()),
        first_day: Some("2026-12-01".into()),
        last_day: Some("2026-12-31".into()),
        ..TakeQuery::default()
    };
    let answer = store.find_takes(&query).unwrap();
    assert_eq!((answer.count, answer.takes.iter().map(|take| take.uuid.as_str()).collect::<Vec<_>>()), (2, vec![TAKE, EXPORT]));
    let (first, second) = (&answer.takes[0], &answer.takes[1]);
    assert!((first.grade - 1.0).abs() < 1e-9 && second.grade < 0.99, "{answer:?}");
    let mut parts: Vec<&str> = first.reasons.iter().map(|reason| reason.part).collect();
    parts.sort_unstable();
    assert_eq!(parts, ["category", "code", "date", "key", "tempo", "words"]);
    assert_eq!(first.title.as_deref(), Some("Winter song"));
    assert_eq!(first.audition, Audition { uuid: TAKE.into(), first_sample: 0, last_sample: Some(999), sample_rate: Some(48_000), is_part: false });
    // This one has no file: nobody can say how long it is.
    assert_eq!((second.audition.last_sample, second.audition.sample_rate), (None, None));
    // Each part has to fit.
    assert!(found(&store, &TakeQuery { key: Some("A".into()), ..query.clone() }).is_empty());
    let page = store.find_takes(&TakeQuery { limit: 1, offset: 1, ..query }).unwrap();
    assert_eq!((page.count, page.takes[0].uuid.as_str()), (2, EXPORT));
}

#[test]
fn the_words_can_be_in_different_texts_and_a_place_is_what_is_played() {
    let folder = Folder::new("takes-words");
    let store = folder.store();
    let path = folder.0.join("take.wav");
    write_wave(&path, TAKE, None, &[0; 3000], &[]);
    store.register_file(&path).unwrap();
    add(&store, TAKE, "titles", main_title("en", "Interview"));
    add(&store, TAKE, "text_lines", json!({"text": "the harbour at night", "position": {"sample": 400, "sample_rate": 48_000, "duration_samples": 100}}));
    let words = |words: &str| store.find_takes(&TakeQuery { words: Some(words.into()), ..TakeQuery::default() }).unwrap();
    let take = words("harbour interview").takes.remove(0);
    assert_eq!(take.audition, Audition { uuid: TAKE.into(), first_sample: 400, last_sample: Some(499), sample_rate: Some(48_000), is_part: true });
    assert!(!words("interview").takes[0].audition.is_part);
    assert_eq!(words("interview boat").count, 0);
    // One word many times is one search.
    assert_eq!(words(&"harbour ".repeat(10_000)).takes, words("harbour").takes);
    // A place without an end goes to the end of the recording. One at another sample rate, or behind the end, is not played.
    for (position, expected) in [(json!({"sample": 900, "sample_rate": 48_000}), (900, true)), (json!({"sample": 900, "sample_rate": 44_100}), (0, false)), (json!({"sample": 1000, "sample_rate": 48_000}), (0, false))] {
        add(&store, TAKE, "events", json!({"kind": "event", "type": {"label": "cue"}, "names": [{"text": "Marker"}], "position": position}));
        let audition = words("marker").takes.remove(0).audition;
        assert_eq!((audition.first_sample, audition.is_part, audition.last_sample), (expected.0, expected.1, Some(999)));
        let entry = store.asset(TAKE).unwrap()["entries"]["events"][0]["entry_id"].as_i64().unwrap();
        store.remove(TAKE, entry, &operator()).unwrap();
    }
}

#[test]
fn a_tempo_or_a_key_that_was_heard_counts_only_where_nobody_declared_one() {
    let folder = Folder::new("takes-heard");
    let store = three_takes(&folder);
    let tempo = |tempo: f64| TakeQuery { tempo: Some(tempo), ..TakeQuery::default() };
    let key = |key: &str| TakeQuery { key: Some(key.into()), ..TakeQuery::default() };
    store.keep_heard_music(TAKE, 1, &heard(120.0, 9, 1.0)).unwrap();
    store.keep_heard_music(EXPORT, 1, &heard(120.0, 9, 0.6)).unwrap();
    store.keep_heard_music(THIRD, 1, &heard(120.0, 9, 1.0)).unwrap();
    assert_eq!(found(&store, &key("Am")), [THIRD, TAKE, EXPORT].map(str::to_string).to_vec(), "the surer one first");
    // The two sure ones have the same grade: an edit of one does not move it.
    for edited in [TAKE, THIRD, TAKE] {
        add(&store, edited, "descriptions", json!({"texts": [{"text": format!("{} edits", store.asset(edited).unwrap()["revision"])}]}));
        store.connection().execute("UPDATE asset SET changed_at = '2027-01-01T00:00:00.000Z' WHERE uuid = ?1", [edited]).unwrap();
        assert_eq!(found(&store, &key("Am")), [THIRD, TAKE, EXPORT].map(str::to_string).to_vec(), "after an edit of {edited}");
        store.connection().execute("UPDATE asset SET changed_at = '2026-01-01T00:00:00.000Z' WHERE uuid = ?1", [edited]).unwrap();
    }
    // A person says 60: the program heard the double.
    add(&store, THIRD, "music", json!({"tempo": 60.0}));
    let answer = store.find_takes(&tempo(60.0)).unwrap();
    assert_eq!(answer.takes.iter().map(|take| take.uuid.as_str()).collect::<Vec<_>>(), [THIRD, TAKE, EXPORT]);
    assert_eq!((answer.takes[0].grade, answer.takes[0].reasons[0].confidence, answer.takes[1].reasons[0].confidence), (1.0, None, Some(1.0)));
    assert!(answer.takes[1].grade < 0.5, "half of the tempo is a weak reason");
    assert_eq!(found(&store, &tempo(120.0)), [TAKE, EXPORT].map(str::to_string).to_vec());
    // It said nothing about the key, so the one that was heard still counts.
    assert!(found(&store, &key("A minor")).contains(&THIRD.to_string()));
    assert!(found(&store, &key("A major")).is_empty());
    assert!(found(&store, &tempo(127.0)).is_empty());
    assert_eq!(found(&store, &TakeQuery { tempo_tolerance: Some(10.0), ..tempo(127.0) }).len(), 2);
}

#[test]
fn a_category_finds_what_is_inside_it() {
    let folder = Folder::new("takes-category");
    let store = three_takes(&folder);
    let list = CategoryList::read("Category,SubCategory,CatID\nTESTBED,THUD,TSTThd\nTESTBED,SQUEAK,TSTSqk\n", None).unwrap();
    let picked = |words: &str| list.pick(None, Some(words), "en", 1)[0]["value"].clone();
    add(&store, TAKE, "subjects", picked("thud"));
    add(&store, EXPORT, "subjects", picked("squeak"));
    add(&store, THIRD, "types", json!({"kind": "genre", "term": {"label": "Jazz", "link": "https://terms.example/genre#3.6.1"}}));
    // A tag is no category.
    add(&store, THIRD, "subjects", json!({"kind": "subject", "texts": [{"text": "thud"}], "type": {"label": "tag"}}));
    let category = |category: &str| {
        let mut takes = found(&store, &TakeQuery { category: Some(category.into()), ..TakeQuery::default() });
        takes.sort_unstable();
        takes
    };
    for (wanted, takes) in [("TSTThd", vec![TAKE]), ("testbed-thud", vec![TAKE]), ("Testbed", vec![TAKE, EXPORT]), ("jazz", vec![THIRD]), ("https://terms.example/genre#3.6", vec![THIRD]), ("https://terms.example/genre#3", vec![THIRD]), ("https://terms.example/genre#3.6.1", vec![THIRD]), ("https://terms.example/genre#3.6.10", vec![]), ("thud", vec![])] {
        assert_eq!(category(wanted), takes, "{wanted}");
    }
    // The category goes into the document like every other subject, and comes back.
    let document = store.ebucore(TAKE).unwrap();
    crate::tests::check_schema(&folder, &document);
    store.import_ebucore(THIRD, &document, &operator()).unwrap();
    assert_eq!(category("TSTThd"), [TAKE, THIRD]);
}

#[test]
fn a_code_is_found_by_its_start_and_the_whole_one_comes_first() {
    let folder = Folder::new("takes-code");
    let store = three_takes(&folder);
    for (uuid, code) in [(TAKE, "HOUSE-10"), (EXPORT, "HOUSE-1"), (THIRD, "OTHER-1")] {
        add(&store, uuid, "identifiers", json!({"value": code, "scheme": {"label": "house number"}}));
    }
    let code = |code: &str| found(&store, &TakeQuery { code: Some(code.into()), ..TakeQuery::default() });
    assert_eq!(code("house 1"), [EXPORT, TAKE]);
    assert_eq!(code(&TAKE.to_uppercase()), [TAKE]);
    assert!(code("10").is_empty());
}

#[test]
fn a_date_is_a_day_a_range_or_a_year() {
    let folder = Folder::new("takes-date");
    let store = three_takes(&folder);
    add(&store, TAKE, "dates", json!({"kind": "issued", "dates": {"date": "2026-12-31", "time": "01:00:00-05:00"}, "broadcast_day": "2026-12-30"}));
    add(&store, EXPORT, "dates", json!({"kind": "produced", "dates": {"year": "2025"}}));
    add(&store, THIRD, "dates", json!({"kind": "produced", "dates": {"start_date": "2026-11-01", "end_date": "2026-11-30"}}));
    let on = |first: Option<&str>, last: Option<&str>, kind: Option<&str>| {
        let mut takes = found(&store, &TakeQuery { first_day: first.map(str::to_string), last_day: last.map(str::to_string), date_kind: kind.map(str::to_string), ..TakeQuery::default() });
        takes.sort_unstable();
        takes
    };
    assert_eq!(on(Some("2026-12-30"), Some("2026-12-30"), None), [TAKE], "its broadcast day");
    assert_eq!(on(Some("2026-11-15"), Some("2026-11-15"), None), [THIRD]);
    assert_eq!(on(None, Some("2025-06-01"), None), [EXPORT]);
    assert_eq!(on(Some("2025-12-31"), None, None), [TAKE, EXPORT, THIRD]);
    assert_eq!(on(Some("2025-12-31"), None, Some("produced")), [EXPORT, THIRD]);
}

#[test]
fn a_recording_is_found_by_the_day_in_its_file() {
    let folder = Folder::new("takes-file-date");
    let store = folder.store();
    let mut broadcast = [0u8; 604];
    broadcast[320..338].copy_from_slice(b"2026-12-2923:59:59");
    let ixml = format!("<BWFXML><FILE_UID>{TAKE}</FILE_UID></BWFXML>");
    let ixml = format!("{ixml}{}", " ".repeat(ixml.len() % 2));
    let mut body = b"WAVE".to_vec();
    for (name, content) in [(b"bext", &broadcast[..]), (b"iXML", ixml.as_bytes())] {
        body.extend([&name[..], &(content.len() as u32).to_le_bytes(), content].concat());
    }
    let path = folder.0.join("take.wav");
    std::fs::write(&path, [b"RIFF", &(body.len() as u32).to_le_bytes()[..], &body].concat()).unwrap();
    store.register_file(&path).unwrap();
    let answer = store.find_takes(&TakeQuery { first_day: Some("2026-12-29".into()), last_day: Some("2026-12-29".into()), ..TakeQuery::default() }).unwrap();
    assert_eq!((answer.count, answer.takes[0].reasons[0].text.as_deref()), (1, Some("created 2026-12-29")));
}

#[test]
fn the_name_of_a_person_who_did_not_agree_is_not_in_the_reasons() {
    let folder = Folder::new("takes-private");
    let store = three_takes(&folder);
    let person = |agreed: bool| if agreed { json!({"who": "person", "names": [{"text": "Testa Undeclared"}], "agreed": true}) } else { json!({"who": "person", "names": [{"text": "Testa Undeclared"}]}) };
    add(&store, TAKE, "people", json!({"kind": "creator", "party": person(false)}));
    add(&store, EXPORT, "events", json!({"kind": "action", "type": {"label": "sings"}, "position": {"sample": 0, "sample_rate": 48_000}, "agent": person(false)}));
    add(&store, THIRD, "people", json!({"kind": "creator", "party": person(true)}));
    let answer = store.find_takes(&TakeQuery { words: Some("testa".into()), ..TakeQuery::default() }).unwrap();
    assert_eq!(answer.count, 3);
    for take in answer.takes {
        assert_eq!(take.reasons[0].text.is_some(), take.uuid == THIRD, "{take:?}");
    }
}

#[test]
fn a_wrong_question_is_refused_with_its_reason() {
    let folder = Folder::new("takes-wrong");
    let store = three_takes(&folder);
    let some = |text: &str| Some(text.to_string());
    for (query, reason) in [
        (TakeQuery::default(), "a search has"),
        (TakeQuery { date_kind: some("issued"), ..TakeQuery::default() }, "a search has"),
        (TakeQuery { words: some("- \""), ..TakeQuery::default() }, "a word"),
        (TakeQuery { key: some("H"), ..TakeQuery::default() }, "key is"),
        (TakeQuery { tempo: Some(f64::NAN), ..TakeQuery::default() }, "tempo is"),
        (TakeQuery { tempo: Some(120.0), tempo_tolerance: Some(-1.0), ..TakeQuery::default() }, "tolerance"),
        (TakeQuery { code: some("--"), ..TakeQuery::default() }, "code"),
        (TakeQuery { category: some(" "), ..TakeQuery::default() }, "category"),
        (TakeQuery { first_day: some("2026-02-30"), ..TakeQuery::default() }, "is not a day"),
        (TakeQuery { first_day: some("2026-02-20"), last_day: some("2026-02-10"), ..TakeQuery::default() }, "after"),
        (TakeQuery { words: Some((0..17).map(|number| format!("word{number} ")).collect()), ..TakeQuery::default() }, "at most 16"),
    ] {
        let result = store.find_takes(&query);
        assert!(matches!(&result, Err(Error::Refused(told)) if told.contains(reason)), "{query:?}: {result:?}");
    }
}

/// Measures a question to a large catalogue: `cargo test --release -p wbs-asset-catalogue -- --ignored --nocapture many_takes`.
#[test]
#[ignore = "it prints how long a question takes"]
fn many_takes() {
    let folder = Folder::new("takes-many");
    let store = folder.store();
    let edit = Edit::by_operator();
    store
        .write(|transaction| {
            for number in 0..20_000u32 {
                let uuid = format!("019b7212-0000-7000-8000-{number:012x}");
                transaction.execute("INSERT INTO asset (uuid, role, registered_at, changed_at) VALUES (?1, 'archived', '', '')", [&uuid])?;
                for (data_type, value) in [("titles", main_title("en", &format!("Take {number} of the winter song"))), ("music", json!({"tempo": 60 + number % 100})), ("identifiers", json!({"value": format!("HOUSE-{number}"), "scheme": {"label": "house number"}}))] {
                    crate::store::add(transaction, &uuid, data_type_of(data_type)?, &value, &edit)?;
                }
            }
            Ok(())
        })
        .unwrap();
    let ask = |name: &str, query: TakeQuery| {
        let started = std::time::Instant::now();
        let count = store.find_takes(&query).unwrap().count;
        println!("{name}: {count} takes of 20000 in {:.0} ms", started.elapsed().as_secs_f64() * 1_000.0);
    };
    ask("a word in every take", TakeQuery { words: Some("winter".into()), ..TakeQuery::default() });
    ask("a rare word", TakeQuery { words: Some("12345".into()), ..TakeQuery::default() });
    ask("a tempo", TakeQuery { tempo: Some(120.0), ..TakeQuery::default() });
    ask("a code", TakeQuery { code: Some("house-777".into()), ..TakeQuery::default() });
    ask("words, tempo and code", TakeQuery { words: Some("winter song".into()), tempo: Some(120.0), code: Some("house".into()), ..TakeQuery::default() });
}
