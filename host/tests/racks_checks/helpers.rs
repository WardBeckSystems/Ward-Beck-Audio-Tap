// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Helpers of host/tests/racks.rs, with its check of GET /api/ports. Why a separate file: racks.rs is at its limit.

/// Asks GET /api/ports until no process is named in `unanswered`, for 60 seconds at most, and gives the last answer.
/// Why: a process of a test Tap on a loaded computer can miss the time limit of one question; one that never answers
/// still fails the check below.
pub fn ports_with_every_answer(ask: impl Fn() -> Option<String>) -> String {
    let end = std::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        let body = ask().expect("GET /api/ports answers");
        let ports_reply: serde_json::Value = serde_json::from_str(&body).expect("GET /api/ports gives JSON");
        if ports_reply["unanswered"] == serde_json::json!([]) || std::time::Instant::now() >= end {
            return body;
        }
        std::thread::sleep(std::time::Duration::from_secs(1));
    }
}

/// Holds the answer to the processes: the supervisor's port of the API (Application Programming Interface) and the
/// private port of each rack process are there, each with the process that holds it.
pub fn each_process_listed(body: &str, port: u16, processes_reply: &serde_json::Value) {
    let ports_reply: serde_json::Value = serde_json::from_str(body).expect("GET /api/ports gives JSON");
    assert_eq!(ports_reply["unanswered"], serde_json::json!([]), "each process answers");
    let mut listed: Vec<&serde_json::Value> = ports_reply["other"].as_array().unwrap().iter().collect();
    listed.extend(ports_reply["rows"].as_array().unwrap().iter().flat_map(|row| row["sockets"].as_array().unwrap()));
    let holds = |number: u64, process: &str| listed.iter().any(|socket| socket["protocol"] == "tcp" && socket["port"] == number && socket["process"] == process);
    assert!(holds(u64::from(port), "supervisor"), "the port of the API: {ports_reply}");
    for rack_entry in processes_reply["racks"].as_array().unwrap().iter().filter(|rack_entry| rack_entry["up"] == true) {
        let name = rack_entry["name"].as_str().unwrap();
        assert!(holds(rack_entry["port"].as_u64().unwrap(), name), "the private port of {name}");
    }
}

/// Gives the process identifier of each process that is up, by name. Why: the kill test compares them before and after.
pub fn process_ids(processes_reply: &serde_json::Value) -> std::collections::BTreeMap<String, i32> {
    processes_reply["racks"]
        .as_array()
        .map(|rack_list| {
            rack_list
                .iter()
                .filter(|rack_entry| rack_entry["up"] == true)
                .filter_map(|rack_entry| Some((rack_entry["name"].as_str()?.to_string(), rack_entry["pid"].as_i64()? as i32)))
                .collect()
        })
        .unwrap_or_default()
}

/// Fails with the first objects that only one of two lists has, and writes all of them to a file that the message
/// names. Why: a list has 20,000 objects, and 20 of a side did not show what the difference was.
pub fn same(first: &std::collections::BTreeSet<String>, second: &std::collections::BTreeSet<String>, what: &str) {
    if first == second {
        return;
    }
    let only = |left: &std::collections::BTreeSet<String>, right| left.difference(right).cloned().collect::<Vec<_>>();
    let (only_first, only_second) = (only(first, second), only(second, first));
    let file = std::env::temp_dir().join(format!("wbs-racks-test-difference-{}.txt", what.replace(' ', "-")));
    let text = format!("{what}\nonly the first ({}):\n{}\nonly the second ({}):\n{}\n", only_first.len(), only_first.join("\n"), only_second.len(), only_second.join("\n"));
    std::fs::write(&file, text).unwrap();
    panic!(
        "{what}: {} and {} objects; only the first has {}, only the second has {} (all of them: {}); the first of each: {:#?}; {:#?}",
        first.len(),
        second.len(),
        only_first.len(),
        only_second.len(),
        file.display(),
        only_first.iter().take(20).collect::<Vec<_>>(),
        only_second.iter().take(20).collect::<Vec<_>>()
    );
}

/// Gives the first argument of the command line of `process_id`. Why: ps shows it (`ward-beck-<name>`).
pub fn first_argument(process_id: i32) -> String {
    std::fs::read(format!("/proc/{process_id}/cmdline"))
        .map(|command_line| String::from_utf8_lossy(command_line.split(|byte| *byte == 0).next().unwrap_or(&[])).into_owned())
        .unwrap_or_default()
}

/// Gives the inode of the file that `process_id` runs. Why: the new binary is a new file.
pub fn executable_inode(process_id: i32) -> u64 {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(format!("/proc/{process_id}/exe")).map(|metadata| metadata.ino()).unwrap_or(0)
}
