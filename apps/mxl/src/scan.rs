// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The scan of all MXL (Media eXchange Layer) domains, the home domain of each flow, and the flows that other writers own.
//!
//! Why a separate file: the scan reads the domains of all writers on this machine. That is a different job from the
//! engine's own flows (lib.rs). Users: GET /api/mxl (plugin.rs), `Locate::scan_all_domains` and
//! `Locate::external_flow`, readout.rs (`find_external`).

use super::*;

/// One copy of a flow: (domain key, domain id, domain label, depth, the domain_id of its flow_def.json, grouphint).
/// Why: `mark_home_domains` compares the copies of each flow.
type FlowCopy = (String, String, String, u64, String, String);

/// Marks one home domain for each flow that is published in more than one domain.
///
/// Each copy gets `home`. The home copy gets `also_in` (the labels of the other domains). The other copies get
/// `home_domain`. The home domain is the first of:
/// 1. The domain whose UUID (Universally Unique Identifier) has the namespace of the flow UUID (the first four groups). For example, the
///    25030044-0440-4415-8000-… flows belong to the 25030044-0440-4415-8000-000000000000 Ward-Beck Test Signals
///    domain.
/// 2. The one domain whose id or label a copy's own flow_def domain_id or grouphint names.
/// 3. The copy with the least nesting (then the domain label order).
///
/// Why: the Tap publishes its Test Signals into domain_1 too, and CBC (Canadian Broadcasting Corporation) containers nest
/// domains. The pages must show
/// each flow one time, in its home domain.
pub(crate) fn mark_home_domains(domains: &mut Map<String, Value>) {
    let text_of = |value: Option<&Value>| value.and_then(|value_inner| value_inner.as_str()).unwrap_or("").to_string();
    // flow_id -> [(domain key, domain id, domain label, depth, the flow_def.json domain_id, grouphint)].
    let mut copies: std::collections::HashMap<String, Vec<FlowCopy>> = std::collections::HashMap::new();
    for (key, domain) in domains.iter() {
        for flow in domain.get("flows").and_then(|value| value.as_array()).into_iter().flatten() {
            let flow_id = match flow.get("flow_id") {
                Some(Value::String(value_inner)) => value_inner.clone(),
                Some(other) => other.to_string(),
                None => continue,
            };
            copies.entry(flow_id).or_default().push((
                key.clone(),
                text_of(domain.get("id")),
                text_of(domain.get("label")),
                flow.get("_depth").and_then(|value| value.as_u64()).unwrap_or(0),
                text_of(flow.get("_def_domain_id")),
                text_of(flow.get("grouphint")),
            ));
        }
    }
    let namespace_of = |uuid: &str| (uuid.len() == 36 && uuid.as_bytes().get(23) == Some(&b'-')).then(|| uuid[..24].to_lowercase());
    let mut home: std::collections::HashMap<String, (String, Vec<String>)> = std::collections::HashMap::new();
    for (flow_id, flow_copies) in &copies {
        let pick = namespace_of(flow_id)
            .and_then(|namespace| flow_copies.iter().find(|copy| namespace_of(&copy.1).as_deref() == Some(namespace.as_str()) && copy.1 != *flow_id))
            .or_else(|| {
                let named: Vec<_> = flow_copies
                    .iter()
                    .filter(|copy| flow_copies.iter().any(|other_copy| (!other_copy.4.is_empty() && other_copy.4 == copy.1) || (!other_copy.5.is_empty() && other_copy.5 == copy.2)))
                    .collect();
                (named.len() == 1).then(|| named[0])
            })
            .or_else(|| flow_copies.iter().min_by(|first, second| first.3.cmp(&second.3).then_with(|| first.0.cmp(&second.0))))
            .map(|copy| copy.0.clone())
            .unwrap_or_default();
        let others = flow_copies.iter().filter(|copy| copy.0 != pick).map(|copy| copy.2.clone()).collect();
        home.insert(flow_id.clone(), (pick, others));
    }
    for (key, domain) in domains.iter_mut() {
        let Some(Value::Array(flows)) = domain.get_mut("flows") else { continue };
        for flow in flows.iter_mut() {
            let Some(flow_object) = flow.as_object_mut() else { continue };
            flow_object.remove("_def_domain_id");
            flow_object.remove("_depth");
            let flow_id = match flow_object.get("flow_id") {
                Some(Value::String(value_inner)) => value_inner.clone(),
                Some(other) => other.to_string(),
                None => continue,
            };
            let Some((home_key, others)) = home.get(&flow_id) else { continue };
            flow_object.insert("home".into(), json!(home_key == key));
            if home_key == key {
                if !others.is_empty() {
                    flow_object.insert("also_in".into(), json!(others));
                }
            } else {
                flow_object.insert("home_domain".into(), json!(home_key));
            }
        }
    }
}

/// Gives true while a writer holds the lock on a flow's `data` file. This TAP counts too, because flock is per open
/// file.
///
/// Why: libmxl and mxl-info show a flow as Active in this way, and the pages must agree with them.
fn writer_holds_lock(data: &Path) -> bool {
    let Ok(file) = OpenOptions::new().read(true).open(data) else { return false };
    if wbs_sys::try_lock_exclusive(&file) {
        wbs_sys::unlock(&file);
        false
    } else {
        true
    }
}

impl MxlEngine {
    /// Scans all domains under the shared memory base, nested domains too. Gives
    /// {domain_label: {id, label, path, description?, flows: [flow_def + domain_label, domain_id, folder, path, flow_id]}}.
    ///
    /// Why: GET /api/mxl and the pickers list every flow on this machine, from all writers.
    pub fn scan_all_domains(&self) -> Value {
        let mut domains = Map::new();
        let base = Path::new(&self.inner.base);
        if !is_folder(base) {
            return Value::Object(domains);
        }
        // Walk every domain under base, nested domains too (base/<domain>/<domain>/…, at most 4 levels). CBC
        // containers mount domain_1 as their MXL root. Thus a domain that they select (for example Ward-Beck Test
        // Signals) is in /dev/shm/mxl/domain_1/domain-wbs-test-signals/. Domains with the same label merge (each
        // flow id one time).
        let mut queue: Vec<(std::path::PathBuf, String, usize)> =
            list_folder(base).into_iter().map(|entry_name| (base.join(&entry_name), entry_name, 0)).collect();
        while let Some((domain_path, entry, depth)) = queue.pop() {
            if !is_folder(&domain_path) || entry.ends_with(".mxl-flow") {
                continue;
            }
            if depth < 4 {
                for sub in list_folder(&domain_path) {
                    let sub_path = domain_path.join(&sub);
                    if !sub.ends_with(".mxl-flow") && is_folder(&sub_path) {
                        queue.insert(0, (sub_path, sub, depth + 1));
                    }
                }
            }
            let domain_path_text = domain_path.to_string_lossy().into_owned();
            let mut meta = Map::new();
            meta.insert("id".into(), json!(entry));
            meta.insert("label".into(), json!(entry));
            meta.insert("path".into(), json!(domain_path_text));
            meta.insert("flows".into(), json!([]));
            let domain_definition_path = domain_path.join("domain_def.json");
            if is_file(&domain_definition_path) {
                if let Some(Value::Object(domain_definition)) = read_json_file(&domain_definition_path) {
                    meta.insert("id".into(), domain_definition.get("id").cloned().unwrap_or_else(|| json!(entry)));
                    meta.insert("label".into(), domain_definition.get("label").cloned().unwrap_or_else(|| json!(entry)));
                    meta.insert("description".into(), domain_definition.get("description").cloned().unwrap_or_else(|| json!("")));
                }
            }
            let mut flows = Vec::new();
            for item in list_folder(&domain_path) {
                let item_path = domain_path.join(&item);
                if !is_folder(&item_path) {
                    continue;
                }
                let flow_definition_path = item_path.join("flow_def.json");
                if !is_file(&flow_definition_path) {
                    continue;
                }
                if let Some(Value::Object(mut flow_definition)) = read_json_file(&flow_definition_path) {
                    // The domain that the flow_def itself names, for mark_home_domains (removed after).
                    let own = flow_definition.get("domain_id").cloned().unwrap_or(Value::Null);
                    flow_definition.insert("_def_domain_id".into(), own);
                    flow_definition.insert("_depth".into(), json!(depth));
                    flow_definition.insert("domain_label".into(), meta["label"].clone());
                    flow_definition.insert("domain_id".into(), meta["id"].clone());
                    flow_definition.insert("folder".into(), json!(item));
                    flow_definition.insert("path".into(), json!(item_path.to_string_lossy()));
                    // The MXL convention: a flow is Active while its writer holds the lock on `data`.
                    flow_definition.insert("active".into(), json!(writer_holds_lock(&item_path.join("data"))));
                    // When the writer made the flow (folder birth time, else the modification time of flow_def.json), and its
                    // age.
                    if let Some(started_at) = flow_started_at(&item_path) {
                        flow_definition.insert("started_at".into(), json_number(wbs_values::round_to_places(started_at, 3)));
                        flow_definition.insert("age_sec".into(), json_number(shown_age((util::now_seconds() - started_at).max(0.0))));
                    }
                    let flow_id = [flow_definition.get("id"), flow_definition.get("flow_id")]
                        .into_iter()
                        .flatten()
                        .find(|value| wbs_values::is_switched_on(value))
                        .cloned()
                        .unwrap_or_else(|| json!(item.replace(".mxl-flow", "")));
                    flow_definition.insert("flow_id".into(), flow_id);
                    flows.push(Value::Object(flow_definition));
                }
            }
            if flows.is_empty() && !is_file(&domain_definition_path) {
                continue; // A plain folder, not a domain.
            }
            let key = match &meta["label"] {
                Value::String(text) => text.clone(),
                other => other.to_string(),
            };
            if let Some(Value::Object(existing)) = domains.get_mut(&key) {
                if let Some(Value::Array(have)) = existing.get_mut("flows") {
                    for flow in flows {
                        if !have.iter().any(|had| had.get("flow_id") == flow.get("flow_id")) {
                            have.push(flow);
                        }
                    }
                }
                continue;
            }
            meta.insert("flows".into(), Value::Array(flows));
            domains.insert(key, Value::Object(meta));
        }
        self.list_unborn(&mut domains);
        mark_home_domains(&mut domains);
        Value::Object(domains)
    }

    /// Adds this engine's unborn flows (no files yet, birth.rs in wbs-mxl) to their domains, with `"born": false`.
    /// A domain that has no folder yet is added under its id.
    ///
    /// Why: rings on want (XTM.WBSps.ca#62). The DMF (Dynamic Media Facility) and the pickers must show every flow that this Tap declares,
    /// also before its first want, so that a user can pick it (the pick is the want).
    fn list_unborn(&self, domains: &mut Map<String, Value>) {
        for flow in self.inner.flows.iter().chain(spitters::live_flows().iter()).filter(|flow| !flow.is_born()) {
            let domain_path = Path::new(flow.flow_folder()).parent().map(|parent| parent.to_string_lossy().into_owned()).unwrap_or_default();
            let key = domains
                .iter()
                .find(|(_, domain)| domain.get("path").and_then(|value| value.as_str()) == Some(domain_path.as_str()))
                .map(|(key, _)| key.clone())
                .unwrap_or_else(|| flow.domain_id.clone());
            let domain = domains.entry(key).or_insert_with(|| {
                json!({"id": flow.domain_id, "label": flow.domain_id, "path": domain_path, "flows": []})
            });
            let (domain_id, domain_label) = (domain["id"].clone(), domain["label"].clone());
            let Some(list) = domain.get_mut("flows").and_then(|value| value.as_array_mut()) else { continue };
            if list.iter().any(|listed| listed.get("flow_id").and_then(|value| value.as_str()) == Some(flow.flow_id.as_str())) {
                continue;
            }
            let mut definition = flow.flow_definition();
            if let Some(object) = definition.as_object_mut() {
                object.insert("_def_domain_id".into(), json!(flow.domain_id));
                object.insert("_depth".into(), json!(0));
                object.insert("domain_label".into(), domain_label);
                object.insert("domain_id".into(), domain_id);
                object.insert("folder".into(), json!(flow.flow_id));
                object.insert("path".into(), json!(flow.flow_folder()));
                object.insert("active".into(), json!(false));
                object.insert("born".into(), json!(false));
                object.remove("created_at_tai_ns");
            }
            list.push(definition);
        }
    }

    /// Gives a flow of any other domain (the CBC MXL continuous layout). The ring length and the batch size come
    /// from its `data` header, the rest from flow_def.json. The result stays in a cache for 5 seconds for each flow id.
    ///
    /// Why: the receivers and the modules read flows of other writers (`Locate::external_flow`).
    pub fn external_flow(&self, flow_id: &str) -> Option<ExternalFlow> {
        {
            let cache = self.inner.external_flows.lock().unwrap();
            if let Some((at, flow)) = cache.get(flow_id) {
                // Look up again a flow that its writer removed. Its ring can be different when it comes back.
                // A listed, unborn flow of another process (no ring yet) stays 1 second.
                let born = flow.exists();
                // A ring that its writer made again with another shape (an unborn listing at 48 kilohertz born at 88.2
                // kilohertz)
                // is looked up again: a reader with the old shape jumps at each wrap (Ward-Beck-Audio-Tap#62).
                let fresh = !born || flow.ring_unchanged();
                if fresh && util::now_seconds() - at < 5.0 && (born || (util::now_seconds() - at < 1.0 && flow.listed())) {
                    if !born {
                        // A look for the facts may have found it first: a reader still asks for its ring.
                        wbs_mxl::want_remote(flow_id);
                    }
                    return Some(flow.clone());
                }
            }
        }
        // A flow that was not found (or not born) in the last second is not looked up again: a split Tap lists many
        // unborn flows, and each look walks every domain (the AES67 (Audio Engineering Society standard 67) adopt asks each one, docs/PROCESSES.md).
        static MISSES: std::sync::Mutex<Option<std::collections::HashMap<String, f64>>> = std::sync::Mutex::new(None);
        let now = util::now_seconds();
        let split = wbs_mxl::rings_listed(); // Only a split Tap lists flows of other processes.
        if split && MISSES.lock().unwrap().as_ref().and_then(|misses| misses.get(flow_id)).is_some_and(|missed_at| now - missed_at < 1.0) {
            return None;
        }
        let found = self.find_external_flow(flow_id);
        let mut misses = MISSES.lock().unwrap();
        let misses = misses.get_or_insert_with(Default::default);
        if found.is_none() && split {
            if misses.len() > 4096 {
                misses.clear();
            }
            misses.insert(flow_id.to_string(), now);
        } else {
            misses.remove(flow_id);
        }
        found
    }

    /// Looks up the flow of `external_flow` (no cache). Why: `external_flow` keeps its hits and misses.
    fn find_external_flow(&self, flow_id: &str) -> Option<ExternalFlow> {
        let listing = self.find_external(flow_id)?;
        let flow_folder = std::path::PathBuf::from(listing.get("path")?.as_str()?);
        // A Ward-Beck ring of another process of the Tap (one process per rack, docs/PROCESSES.md).
        if !flow_folder.join("data").exists() {
            let label = listing.get("label").and_then(|value| value.as_str()).unwrap_or(flow_id);
            let domain_label = listing.get("domain_label").and_then(|value| value.as_str()).unwrap_or("");
            let flow = match ExternalFlow::native(flow_id, label, domain_label, flow_folder.clone()) {
                Some(flow) => flow,
                None => {
                    // Listed but unborn (a split Tap): ask its writer's process for its ring (wbs_mxl birth.rs), and
                    // give its facts from the listing meanwhile.
                    let definition: Value = std::fs::read(flow_folder.join("flow_def.json")).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok())?;
                    let flow = ExternalFlow::unborn(flow_id, &definition, domain_label, flow_folder)?;
                    wbs_mxl::want_remote(flow_id);
                    flow
                }
            };
            self.inner.external_flows.lock().unwrap().insert(flow_id.to_string(), (util::now_seconds(), flow.clone()));
            return Some(flow);
        }
        let mut header = vec![0u8; 0x90];
        File::open(flow_folder.join("data")).ok()?.read_exact(&mut header).ok()?;
        let header_word_at = |offset: usize| u32::from_le_bytes([header[offset], header[offset + 1], header[offset + 2], header[offset + 3]]) as usize;
        let number_of = |value: Option<&Value>| value.and_then(|value_inner| value_inner.as_u64().or_else(|| value_inner.get("numerator").and_then(|number| number.as_u64())));
        let channel_count = number_of(listing.get("channel_count")).map(|number| number as usize).unwrap_or_else(|| header_word_at(0x88)).max(1);
        let flow = ExternalFlow {
            flow_id: flow_id.to_string(),
            label: listing.get("label").and_then(|value| value.as_str()).unwrap_or(flow_id).to_string(),
            domain_id: listing.get("domain_label").and_then(|value| value.as_str()).unwrap_or("").to_string(),
            channel_count,
            sample_rate: number_of(listing.get("sample_rate")).unwrap_or(48000) as u32,
            quantum: header_word_at(0x30).clamp(1, 48000),
            buffer_length: header_word_at(0x8C),
            folder: flow_folder,
        };
        if flow.buffer_length == 0 {
            return None;
        }
        self.inner.external_flows.lock().unwrap().insert(flow_id.to_string(), (util::now_seconds(), flow.clone()));
        Some(flow)
    }

    /// Finds the flow_def of a flow by its flow_id, id or folder name, in the scan. The home copy wins; else any
    /// copy.
    ///
    /// Why: `external_flow` and the readouts must find a flow of another writer.
    pub(crate) fn find_external(&self, flow_id: &str) -> Option<Value> {
        let mut other_copy = None; // A copy outside the flow's home domain, when there is no home copy.
        // One walk of the domains serves the look-ups of 1 second. Why: a split Tap lists hundreds of flows of its other
        // processes, and a caller that asks each one (the AES67 adopt) walked every domain for each (docs/PROCESSES.md).
        static SCAN: std::sync::Mutex<Option<(f64, String, std::sync::Arc<Value>)>> = std::sync::Mutex::new(None);
        let now = util::now_seconds();
        let scan = if wbs_mxl::rings_listed() {
            let mut cached = SCAN.lock().unwrap();
            match cached.as_ref() {
                Some((scanned_at, scanned_base, scan_value)) if now - scanned_at < 1.0 && *scanned_base == self.inner.base => scan_value.clone(),
                _ => {
                    let scan_value = std::sync::Arc::new(self.scan_all_domains());
                    *cached = Some((now, self.inner.base.clone(), scan_value.clone()));
                    scan_value
                }
            }
        } else {
            std::sync::Arc::new(self.scan_all_domains())
        };
        if let Value::Object(domains) = &*scan {
            for domain in domains.values() {
                if let Some(Value::Array(flows)) = domain.get("flows") {
                    for flow in flows {
                        let hit = ["flow_id", "id", "folder"]
                            .iter()
                            .any(|key| flow.get(*key).and_then(|scan_value| scan_value.as_str()) == Some(flow_id));
                        if hit && flow.get("home") != Some(&Value::Bool(false)) {
                            return Some(flow.clone());
                        }
                        if hit && other_copy.is_none() {
                            other_copy = Some(flow.clone());
                        }
                    }
                }
            }
        }
        other_copy
    }
}
