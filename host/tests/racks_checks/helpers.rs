// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Helpers of host/tests/racks.rs, with its check of GET /api/ports. Why a separate file: racks.rs is at its limit.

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
