// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the routes, on the database of the test program (wbs_log gives each test program a folder of its own).

use super::*;
use wbs_common::guard::Caller;
use wbs_plugin::reply::Reply;

#[path = "groups_tests.rs"]
mod groups;
#[path = "measured_tests.rs"]
mod measured;

pub(crate) const ASSET: &str = "019b7212-0000-7000-8000-00000000000a";

/// Sends a request to the plugin. Gives the status and the body.
fn send(method: &str, path: &str, text: &str) -> (u16, String) {
    static PLUGGED: std::sync::Once = std::sync::Once::new();
    PLUGGED.call_once(plug);
    let result = if method == "GET" { wbs_plugin::route_get(path, text) } else { wbs_plugin::route_post(path, text) };
    match result.unwrap().unwrap() {
        Reply::Json(status, body) | Reply::Raw(status, _, body) => (status, String::from_utf8(body).unwrap()),
        Reply::Empty(status) => (status, String::new()),
        Reply::Html(body) => (200, body.into()),
    }
}

pub(crate) fn get_at(path: &str, query: &str) -> (u16, Value) {
    let (status, body) = send("GET", path, query);
    (status, serde_json::from_str(&body).unwrap())
}

pub(crate) fn post_at(path: &str, body: Value) -> (u16, Value) {
    let (status, body) = send("POST", path, &body.to_string());
    (status, serde_json::from_str(&body).unwrap())
}

pub(crate) fn get(query: &str) -> (u16, Value) {
    get_at("/api/catalogue", query)
}

pub(crate) fn act(body: Value) -> (u16, Value) {
    post_at("/api/catalogue", body)
}

/// Checks the plan of the asset, which has no history yet.
fn the_plan_is_beside_the_history() {
    let plan = json!({"event_id": "urn:example:plan:1", "date": "2026-12-31", "time": "23:58:00Z", "channel": {"name": "Two"}});
    assert_eq!(act(json!({"action": "add", "uuid": ASSET, "data_type": "planning", "value": plan})).0, 200);
    assert_eq!(get(&format!("reconcile={ASSET}")).1["planned"][0]["as_run"], json!(null));
    assert_eq!(get(&format!("reconcile={ASSET}&tolerance=soon")).0, 400);
}

/// Checks the provider and the two forms of the document. It needs the plan of the asset.
fn the_provider_is_in_the_documents() {
    let provider = json!({"who": "organisation", "names": [{"text": "Example Archive"}]});
    assert_eq!(get("provider=1").1, json!({"provider": null}));
    assert_eq!(act(json!({"action": "provider", "provider": provider})).0, 200);
    assert_eq!(get("provider=1").1["provider"]["names"][0]["text"], "Example Archive");
    assert!(send("GET", "/api/catalogue/ebucore", &format!("uuid={ASSET}")).1.contains("Example Archive"));
    let (status, linked) = send("GET", "/api/catalogue/ebucore", &format!("uuid={ASSET}&form=rdf"));
    assert!(status == 200 && linked.contains("<ec:PublicationPlan>"), "{linked}");
    assert_eq!(send("GET", "/api/catalogue/ebucore", &format!("uuid={ASSET}&form=card")).0, 400);
}

/// Checks the tiers that need a privileged action (WardBeckSystems/WBSps.ca-Site-building-tools#161).
fn the_other_tiers_are_not_edited_without_a_privileged_action() {
    for (data_type, tier) in [("formats", "technical"), ("loudness", "technical"), ("publication_history", "technical"), ("rights", "rights")] {
        let (status, answer) = act(json!({"action": "add", "uuid": ASSET, "data_type": data_type, "value": {}}));
        assert!(status == 400 && answer["error"].as_str().unwrap().contains(&format!("the {tier} tier")), "{answer}");
    }
}

/// Sends a request as this caller, for the route `asked`.
pub(crate) fn act_as(caller: Caller, asked: &str, body: &Value) -> (u16, Value) {
    let who = wbs_plugin::rewindle::Who::named("xtm:page");
    wbs_plugin::caller::as_caller(asked, caller, || wbs_plugin::rewindle::as_client(who, || act(body.clone())))
}

/// Only this computer with the token does a privileged action, until the owner's file says otherwise.
fn a_privileged_action_needs_the_right_caller_and_a_reason() {
    const ROUTE: &str = "/api/catalogue";
    const TRUSTED: Caller = Caller::ThisComputerWithToken;
    let request = |number: u32, reason: Value| json!({"action": "add", "uuid": ASSET, "data_type": "rights", "value": {"rights_id": format!("urn:example:rights:{number}")}, "privileged": {"reason": reason}});
    let is_refused = |(status, answer): (u16, Value), reason: &str| assert!(status == 400 && answer["error"].as_str().unwrap().contains(reason), "{answer}");
    let first = request(1, json!("the contract came"));
    is_refused(act(first.clone()), "not for inside");
    for (caller, name) in [(Caller::Inside, "inside"), (Caller::AnotherComputer, "another-computer"), (Caller::ThisComputer, "this-computer")] {
        is_refused(act_as(caller, ROUTE, &first), &format!("not for {name}: its role editor"));
    }
    // A trusted caller of another route lends its right to nobody.
    is_refused(act_as(TRUSTED, "/api/logic", &first), "not for inside");
    is_refused(act_as(TRUSTED, ROUTE, &request(1, json!(" "))), "the reason of a privileged action");
    is_refused(act_as(TRUSTED, ROUTE, &request(1, Value::Null)), "invalid type");
    let mut without = first.clone();
    without.as_object_mut().unwrap().remove("privileged");
    is_refused(act_as(TRUSTED, ROUTE, &without), "the rights tier");
    assert_eq!(get("history=1").1, json!({"history": []}));
    assert_eq!(act_as(TRUSTED, ROUTE, &first).0, 200);
    let record = &get(&format!("history={ASSET}")).1["history"][0];
    assert_eq!((&record["caller"], &record["role"], &record["client"], &record["reason"], &record["old"]), (&json!("this-computer-with-token"), &json!("keeper"), &json!("xtm:page"), &json!("the contract came"), &Value::Null));
    let roles = get("roles=1").1;
    assert_eq!((&roles["callers"]["this-computer"], &roles["from"], &roles["has_token"], &roles["error"]), (&json!("editor"), &json!("delivered"), &json!(false), &Value::Null));
    // The owner gives this computer the rights without the token. No restart is needed.
    let path = file().with_file_name("catalogue-roles.json");
    let owner = json!({"roles": {"editor": ["descriptive"], "rights-manager": ["descriptive", "rights"]},
        "callers": {"inside": "editor", "another-computer": "editor", "this-computer": "rights-manager", "this-computer-with-token": "rights-manager"}});
    std::fs::write(&path, owner.to_string()).unwrap();
    assert_eq!(act_as(Caller::ThisComputer, ROUTE, &request(2, json!("the owner said so"))).0, 200);
    assert_eq!(get("roles=1").1["from"], "file");
    // A broken file closes the privileged actions, also for the caller that the delivered roles trust, and nothing else.
    std::fs::write(&path, "{").unwrap();
    is_refused(act_as(TRUSTED, ROUTE, &request(3, json!("a reason"))), "catalogue-roles.json");
    assert!(get("roles=1").1["error"].as_str().unwrap().contains("catalogue-roles.json"));
    let title = json!({"kind": "alternative", "texts": [{"text": "Still open"}]});
    assert_eq!(act(json!({"action": "add", "uuid": ASSET, "data_type": "titles", "value": title})).0, 200);
    std::fs::remove_file(&path).unwrap();
    // A page finds the tier of each field.
    let fields = get("fields=1").1;
    let events = fields["data_types"].as_array().unwrap().iter().find(|data_type| data_type["name"] == "events").unwrap();
    assert!(events["fields"].as_array().unwrap().contains(&json!({"field": "position.timecode", "tier": "technical"})));
    assert_eq!((get("history=1&before=x").0, get("history=take").0), (400, 400));
}

/// A correction goes to what was made from the asset, after its preview (WardBeckSystems/WBSps.ca-Site-building-tools#162).
fn a_correction_goes_down_after_its_preview() {
    const SOURCE: &str = "019b7212-0000-7000-8000-0000000000a1";
    const COPY: &str = "019b7212-0000-7000-8000-0000000000a2";
    for body in [
        json!({"action": "register", "uuid": SOURCE}), json!({"action": "register", "uuid": COPY}),
        json!({"action": "add", "uuid": COPY, "data_type": "relations", "value": {"relation": "isDerivedFrom", "target": {"asset": SOURCE}}}),
        json!({"action": "add", "uuid": SOURCE, "data_type": "titles", "value": {"kind": "main", "texts": [{"text": "Snow"}]}}),
    ] {
        assert_eq!(act(body).0, 200);
    }
    let question = format!("propagate={SOURCE}&data_type=titles");
    let seen = get(&question).1;
    assert_eq!((&seen["count"], &seen["changes"][0]["uuid"], &seen["needs"]), (&json!(1), &json!(COPY), &json!(["descriptive"])));
    let correct = |plan: &Value| act(json!({"action": "propagate", "uuid": SOURCE, "data_type": "titles", "plan": plan}));
    assert_eq!(act(json!({"action": "inheritance", "uuid": COPY, "data_type": "titles", "kind": "main", "local": true})).0, 200);
    assert_eq!(correct(&seen["plan"]).0, 409);
    assert_eq!(act(json!({"action": "inheritance", "uuid": COPY, "data_type": "titles", "kind": "main"})).0, 400, "local is missing");
    assert_eq!(act(json!({"action": "inheritance", "uuid": COPY, "data_type": "titles", "kind": "main", "local": false})).0, 200);
    assert_eq!(correct(&get(&question).1["plan"]), (200, json!({"uuid": SOURCE, "data_type": "titles", "changed": 1, "files": 0})));
    assert_eq!(get(&format!("uuid={COPY}")).1["inheritance"], json!([{"data_type": "titles", "kind": "main", "state": "inherited", "from": SOURCE}]));
    for wrong in [format!("propagate={SOURCE}"), format!("{question}&delivered=yes"), format!("propagate={SOURCE}&data_type=formats"), format!("{question}&limit=0")] {
        assert_eq!(get(&wrong).0, 400, "{wrong}");
    }
    assert_eq!(get("propagate=019b7212-0000-7000-8000-0000000000a3&data_type=titles").0, 404);
}

/// The undo puts back parameters and values of the statebase. The catalogue declares none, so an undo cannot bring an old value
/// back past the history. (A control protocol that calls the route itself is `inside`, as above.)
fn the_undo_has_no_way_in() {
    assert!(wbs_plugin::params::all().is_empty());
    assert!(wbs_plugin::rewindle::log().changes.is_empty(), "the edits so far are not in the log of the undo");
}

/// Adds an item at 1 a.m. that is on the broadcast day before, and reads both days.
fn check_broadcast_day() {
    let item = json!({"kind": "issued", "dates": {"date": "2026-12-31", "time": "01:00:00-05:00"}, "broadcast_day": "2026-12-30"});
    assert_eq!(act(json!({"action": "add", "uuid": ASSET, "data_type": "dates", "value": item})).0, 200);
    let (status, answer) = get("broadcast_day=2026-12-30");
    assert_eq!((status, &answer["dates"][0]["uuid"], &answer["dates"][0]["date"]), (200, &json!(ASSET), &json!("2026-12-31")));
    assert_eq!(get("broadcast_day=2026-12-31").1, json!({"dates": []}));
    assert_eq!(get("broadcast_day=today").0, 400);
}

/// Adds a person who did not agree to be named. The page shows the name, and the document does not have it.
fn check_people() {
    let person = json!({"kind": "creator", "party": {"who": "person", "names": [{"text": "Testa Undeclared"}]}});
    let (status, asset) = act(json!({"action": "add", "uuid": ASSET, "data_type": "people", "value": person}));
    assert_eq!((status, &asset["entries"]["people"][0]["value"], &asset["entries"]["people"][0]["may_leave"]), (200, &person, &json!(false)));
    assert!(!send("GET", "/api/catalogue/ebucore", &format!("uuid={ASSET}")).1.contains("Testa"));
}

/// The quarantine and the last check, as their own routes give them.
struct Reporters;
pub(crate) static REPORTS: std::sync::Mutex<[Option<Value>; 3]> = std::sync::Mutex::new([None, None, None]);

impl wbs_plugin::Plugin for Reporters {
    fn name(&self) -> &'static str {
        "reporters"
    }

    fn get(&self, path: &str, query: &str) -> Option<wbs_plugin::RouteResult> {
        let place = ["/api/import", "/api/ledger/scrub", "/api/sprockets/asset"].iter().position(|own| *own == path)?;
        assert!(["quarantine=1", ""].contains(&query) || query.starts_with("uuid="), "{query}");
        REPORTS.lock().unwrap()[place].as_ref().map(|report| Ok(wbs_plugin::json_reply(report)))
    }
}

/// Checks the list for one asset, and for everything that is quarantined or damaged now. `ASSET` is derived from `source`.
fn what_a_bad_recording_affects(source: &str) {
    let expected = json!({"uuid": ASSET, "steps": 1, "source": source, "through": {"asset": source, "relation": "isDerivedFrom"}, "in_catalogue": true, "files": []});
    assert_eq!(get(&format!("affected={source}")), (200, json!({"count": 1, "complete": true, "affected": [expected]})));
    assert_eq!((get("affected=take").0, get(&format!("affected={source}&limit=0")).0), (400, 400));
    // Nobody can be asked: that is told, and is not the same as nothing bad.
    wbs_plugin::register(&Reporters);
    let (_, answer) = get("affected=1");
    assert_eq!((&answer["count"], &answer["sources"], answer["not_known"].as_array().unwrap().len()), (&json!(0), &json!([]), 2), "{answer}");
    let other = "019b7212-0000-7000-8000-00000000000e";
    *REPORTS.lock().unwrap() = [
        Some(json!({"quarantine": [{"uuid": source, "path": "/store/Quarantine/take.wav", "reasons": ["cut short"]}], "closed": ["/other"]})),
        Some(json!({"run": {"finished": "2026-12-31T00:00:00Z", "unread": []}, "error": null, "problems": [
            {"path": "/bin/take.wav", "asset": source, "outcome": "changed", "good_copies": ["/copy/take.wav"]},
            {"path": "/bin/lost.wav", "asset": other, "outcome": "missing", "good_copies": []},
            {"path": "/bin/old.wav", "asset": null, "outcome": "unreadable", "message": "input/output error", "good_copies": []}]})),
        None,
    ];
    let (_, answer) = get("affected=1");
    assert_eq!((&answer["count"], &answer["affected"][0]["uuid"], &answer["not_known"]), (&json!(1), &json!(ASSET), &json!(["/api/import: the store /other is not open"])));
    let faults = json!([
        {"fault": "quarantined", "path": "/store/Quarantine/take.wav", "reasons": ["cut short"], "good_copies": []},
        {"fault": "changed", "path": "/bin/take.wav", "reasons": [], "good_copies": ["/copy/take.wav"]}]);
    assert_eq!((&answer["sources"][0], &answer["sources"][1]["uuid"]), (&json!({"uuid": source, "faults": faults}), &json!(other)));
    assert_eq!(answer["without_identity"], json!([{"fault": "unreadable", "path": "/bin/old.wav", "reasons": ["input/output error"], "good_copies": []}]));
    // A check that never ran, or did not finish, says nothing about the recordings.
    REPORTS.lock().unwrap()[1] = Some(json!({"run": null, "problems": [], "error": "the disk is full"}));
    assert_eq!(get("affected=1").1["not_known"].as_array().unwrap().len(), 3);
    *REPORTS.lock().unwrap() = [None, None, None];
}

const MOVED: &str = "019b7212-0000-7000-8000-00000000000f";

/// Writes a WAVE file of no audio with this UUID (Universally Unique Identifier).
pub(crate) fn write_wave(path: &Path, uuid: &str) {
    let ixml = format!("<BWFXML><FILE_UID>{uuid}</FILE_UID></BWFXML>  ");
    let ixml = &ixml[..ixml.len() / 2 * 2];
    std::fs::write(path, [&b"RIFF"[..], &(ixml.len() as u32 + 20).to_le_bytes(), b"WAVEiXML", &(ixml.len() as u32).to_le_bytes(), ixml.as_bytes(), b"data\0\0\0\0"].concat()).unwrap();
}

/// Checks the resolver: a file at its known place, a moved one, another one at the old place, and places that nobody can look at.
fn an_address_gives_the_file_where_it_is_now() {
    let folder = wbs_log::test_folder().unwrap().join("addresses");
    std::fs::create_dir_all(folder.join("store")).unwrap();
    let folder = folder.canonicalize().unwrap();
    let (first, moved) = (folder.join("take.wav"), folder.join("store/night.wav"));
    write_wave(&first, MOVED);
    assert_eq!(act(json!({"action": "register", "path": first})).0, 200);
    let address = format!("urn:uuid:{MOVED}");
    let resolve = || get(&format!("address={address}")).1;
    let expected = json!({"address": address, "uuid": MOVED, "state": "found", "files": [{"path": first, "from": "catalogue"}], "reason": null, "away": [], "absent": [], "not_asked": []});
    assert_eq!((resolve(), get(&format!("address={MOVED}")).1), (expected.clone(), expected));
    assert_eq!(get("address=take.wav").0, 400);
    // It moved, and another file has its place. Without the other programs nobody knows whether it is gone.
    std::fs::rename(&first, &moved).unwrap();
    write_wave(&first, ASSET);
    let answer = resolve();
    assert_eq!((&answer["state"], &answer["files"], answer["not_asked"].as_array().unwrap().len()), (&json!("unknown"), &json!([]), 2), "{answer}");
    let path = Path::new("/no drive");
    *REPORTS.lock().unwrap() = [Some(json!({"stores": [{"store": folder.join("store"), "open": true}, {"store": path, "open": false}]})), None, Some(json!({"files": [{"path": first}], "searched": []}))];
    let ask = || wbs_asset_address::ask(&wbs_asset_address::Address::of_uuid(MOVED).unwrap());
    assert_eq!(resolve()["files"], json!([{"path": moved, "from": "imports"}]), "the file at the old place is another one");
    assert_eq!(ask(), wbs_asset_address::Answer::Found(moved.clone()), "as the carts and the players ask it");
    std::fs::remove_file(&moved).unwrap();
    let answer = resolve();
    assert_eq!((&answer["state"], &answer["absent"]), (&json!("not found"), &json!([path])));
    assert_eq!(ask(), wbs_asset_address::Answer::NotFound("not there now: /no drive".into()));
    *REPORTS.lock().unwrap() = [None, None, None];
}

/// Checks the document with named data types only, as a package that leaves asks for it: it never has the rights.
fn check_the_named_data_types() {
    let only = |data_types: &str| send("GET", "/api/catalogue/ebucore", &format!("uuid={ASSET}&data_types={data_types}"));
    assert!(only("titles,languages").1.contains("Nuit d’été") && !only("languages").1.contains("Nuit d’été"));
    for (data_types, reason) in [("titles,rights", "stay in the catalogue"), ("tittles", "no data type"), ("", "no data type")] {
        let (status, answer) = only(data_types);
        assert!(status == 400 && answer.contains(reason), "{answer}");
    }
}

/// Checks the sidecars: off until they are asked for, written by the queue, compared, imported and accepted
/// (WardBeckSystems/WBSps.ca-Site-building-tools#163).
fn a_sidecar_is_written_where_a_person_asks() {
    const TAKE: &str = "019b7212-0000-7000-8000-0000000000b1";
    let folder = wbs_log::test_folder().unwrap().join("sidecars");
    std::fs::create_dir_all(&folder).unwrap();
    let folder = folder.canonicalize().unwrap();
    let (take, sidecar) = (folder.join("take.wav"), folder.join("take.wav.ebucore.xml"));
    let ixml = format!("<BWFXML><FILE_UID>{TAKE}</FILE_UID><WARD_BECK><AUDIO_SHA256>{}</AUDIO_SHA256></WARD_BECK></BWFXML>", "a".repeat(64));
    let ixml = format!("{ixml}{}", " ".repeat(ixml.len() % 2));
    std::fs::write(&take, [&b"RIFF"[..], &(ixml.len() as u32 + 20).to_le_bytes(), b"WAVEiXML", &(ixml.len() as u32).to_le_bytes(), ixml.as_bytes(), b"data\0\0\0\0"].concat()).unwrap();
    assert_eq!(act(json!({"action": "register", "path": take})).0, 200);
    let run = || queue::run_all(&open().unwrap()).unwrap();
    run();
    assert!(!sidecar.exists() && get("sidecars=1").1 == json!({"folders": [], "sidecars": []}));
    assert_eq!(act(json!({"action": "profile", "name": "archive", "data_types": ["titles"]})).0, 200);
    assert_eq!(act(json!({"action": "sidecar_folder", "folder": folder})).0, 400, "the profile is missing");
    assert_eq!(act(json!({"action": "sidecar_folder", "folder": folder, "profile": "archive"})).0, 200);
    run();
    assert_eq!(get("sidecars=1").1["sidecars"][0]["state"], "done");
    let text = std::fs::read_to_string(&sidecar).unwrap();
    std::fs::write(&sidecar, text.replace("<ebucore:coreMetadata>", "<ebucore:coreMetadata><ebucore:title><dc:title>By hand</dc:title></ebucore:title>")).unwrap();
    let question = format!("sidecar={}", take.display());
    let seen = get(&question).1;
    assert_eq!((&seen["differences"][0]["state"], &seen["is_of_this_catalogue"]), (&json!("only_in_sidecar"), &json!(false)), "{seen}");
    let import = |checksum: &Value, choices: Value| act(json!({"action": "sidecar_import", "path": take, "sidecar_sha256": checksum, "choices": choices}));
    assert_eq!((import(&json!("old"), json!({})).0, import(&seen["sidecar_sha256"], json!({"titles": "overwrite"})).0), (409, 400));
    let (status, done) = import(&seen["sidecar_sha256"], json!({}));
    assert_eq!((status, &done["added"], &done["asset"]["entries"]["titles"][0]["source"]), (200, &json!(1), &json!({"kind": "import", "reference": "EBUCore sidecar"})), "{done}");
    let (status, filled) = act(json!({"action": "sidecar_fill", "folder": folder}));
    assert_eq!((status, &filled["count"], &filled["recordings"][0]["added"]), (200, &json!(1), &json!(0)));
    assert_eq!(act(json!({"action": "sidecar_accept", "path": take, "sidecar_sha256": seen["sidecar_sha256"]})).0, 200);
    run();
    assert!(std::fs::read_to_string(&sidecar).unwrap().contains("By hand") && get(&question).1["differences"] == json!([]));
    assert_eq!(act(json!({"action": "sidecar_folder", "folder": folder, "profile": null})).0, 200);
    assert_eq!((get("sidecar=/nowhere.wav").0, act(json!({"action": "sidecar_folder", "folder": folder, "profile": 7})).0), (404, 400));
}

/// One test, because every part of it works on the one database of the program.
#[test]
fn the_routes_register_edit_search_and_export() {
    assert!(wbs_log::test_folder().is_some_and(|folder| file().starts_with(folder)), "never the database of the user");
    assert_eq!(get("").1["state"], "ready");
    assert!(!file().exists(), "to read the state makes no database");
    assert_eq!(act(json!({"action": "register", "uuid": ASSET})).0, 200);
    let title = json!({"kind": "main", "texts": [{"language": "fr-CA", "text": "Nuit d’été"}]});
    let (status, asset) = act(json!({"action": "add", "uuid": ASSET, "data_type": "titles", "value": title, "revision": 0, "source": {"kind": "operator", "name": "A. Person"}}));
    assert_eq!((status, &asset["entries"]["titles"][0]["value"]), (200, &title));
    // The edit is found by the next request.
    let (_, answer) = get("search=nuit+ete&language=fr");
    assert_eq!(answer["found"][0]["uuid"], ASSET);
    let entry = asset["entries"]["titles"][0]["entry_id"].clone();
    let (status, _) = act(json!({"action": "change", "uuid": ASSET, "entry_id": entry, "value": title, "revision": 0}));
    assert_eq!(status, 409);
    let (status, document) = send("GET", "/api/catalogue/ebucore", &format!("uuid={ASSET}"));
    assert!(status == 200 && document.contains("Nuit d’été") && !document.contains("A. Person"), "{document}");
    check_the_named_data_types();
    let (status, answer) = act(json!({"action": "import", "uuid": ASSET, "xml": document}));
    assert_eq!((status, &answer["imported"]["added"]), (200, &json!(0)));
    assert_eq!(act(json!({"action": "remove", "uuid": ASSET, "entry_id": entry})).0, 200);
    // A relation is read from its other end too, also when that asset is not in the catalogue.
    let source = "019b7212-0000-7000-8000-00000000000c";
    let (status, asset) = act(json!({"action": "add", "uuid": ASSET, "data_type": "relations", "value": {"relation": "isDerivedFrom", "target": {"asset": source}}}));
    assert_eq!(status, 200, "{asset}");
    assert_eq!(get(&format!("lineage={source}")).1["descendants"], json!([{"uuid": ASSET, "steps": 1, "in_catalogue": true}]));
    assert_eq!(get("lineage=019b7212-0000-7000-8000-00000000000d").0, 404);
    assert_eq!(get("search=nuit").1, json!({"found": []}));
    what_a_bad_recording_affects(source);
    an_address_gives_the_file_where_it_is_now();
    the_plan_is_beside_the_history();
    the_provider_is_in_the_documents();
    the_other_tiers_are_not_edited_without_a_privileged_action();
    a_privileged_action_needs_the_right_caller_and_a_reason();
    the_undo_has_no_way_in();
    // What everybody can read of the state has no metadata in it.
    assert_eq!(get("").1["assets"], 2);
    assert_eq!(get("assets=0").1["assets"].as_array().unwrap().len(), 2);
    assert_eq!(get("queue=1").1, json!({"queue": []}));
    check_broadcast_day();
    check_people();
    a_correction_goes_down_after_its_preview();
    crate::holds::tests::states_holds_and_the_question_before_a_deletion();
    a_sidecar_is_written_where_a_person_asks();
    crate::tiers::tests::a_take_goes_to_a_tier_and_comes_back();
    for (body, status, reason) in [
        (json!({"action": "dance"}), 400, "unknown variant"),
        (json!({"action": "add", "uuid": ASSET}), 400, "missing field"),
        (json!({"action": "archive", "uuid": ASSET, "sure": true}), 400, "unknown field"),
        (json!({"action": "provider"}), 400, "missing field"),
        (json!({"action": "provider", "provider": {}}), 400, "missing field `who`"),
        (json!({"action": "register"}), 400, "a path or a uuid"),
        (json!({"action": "archive", "uuid": "019b7212-0000-7000-8000-00000000000b"}), 404, "no such asset"),
        (json!({"action": "file_profile", "path": "/nowhere.wav", "profile": null}), 404, "no such file"),
        (json!({"action": "register", "path": "/nowhere.wav"}), 404, "nowhere"),
    ] {
        let (given, answer) = act(body.clone());
        assert!(given == status && answer["error"].as_str().unwrap().contains(reason), "{body}: {given} {answer}");
    }
    assert_eq!(send("POST", "/api/catalogue", "[]").0, 400);
    assert_eq!(send("GET", "/api/catalogue/ebucore", "").0, 400);
    assert_eq!(get("uuid=x").0, 400);
    crate::notes::check();
    crate::audio_definition_model::check();
    assert!(wbs_plugin::quiet_post("/api/catalogue", "{}"), "the body does not go into the log");
    let log = std::fs::read_to_string(wbs_log::log_path()).unwrap_or_default();
    assert!(!log.contains("Nuit") && !log.contains("A. Person") && !log.contains("Testa") && !log.contains("Too loud"), "{log}");
    crate::listener::tests::a_take_is_listened_to_found_and_compared();
    crate::unregistered::tests::what_nobody_registered_is_listed_and_kept();
    crate::trail::tests::every_registration_change_read_and_deletion_is_in_the_ledger();
    // The last two: the lists are one value for the whole program, and the groups add many entries to the ledger.
    crate::terms::check();
    groups::check();
    measured::check();
}
