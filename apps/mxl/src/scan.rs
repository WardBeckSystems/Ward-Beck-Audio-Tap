// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The scan of all MXL domains, the home domain of each flow, and the flows that other writers own.
//!
//! Why a separate file: the scan reads the domains of all writers on this machine. That is a different job from the
//! engine's own flows (lib.rs). Users: GET /api/mxl (plugin.rs), `Locate::scan_all_domains` and
//! `Locate::external_flow`, readout.rs (`find_external`).

use super::*;

/// One copy of a flow: (domain key, domain id, domain label, depth, def domain_id, grouphint).
/// Why: `mark_home_domains` compares the copies of each flow.
type FlowCopy = (String, String, String, u64, String, String);

/// Marks one home domain for each flow that is published in more than one domain.
///
/// Each copy gets `home`. The home copy gets `also_in` (the labels of the other domains). The other copies get
/// `home_domain`. The home domain is the first of:
/// 1. The domain whose UUID has the namespace of the flow UUID (the first four groups). For example, the
///    25030044-0440-4415-8000-… flows belong to the 25030044-0440-4415-8000-000000000000 Ward-Beck Test Signals
///    domain.
/// 2. The one domain whose id or label a copy's own flow_def domain_id or grouphint names.
/// 3. The copy with the least nesting (then the domain label order).
///
/// Why: the Tap publishes its Test Signals into domain_1 too, and CBC containers nest domains. The pages must show
/// each flow one time, in its home domain.
pub(crate) fn mark_home_domains(domains: &mut Map<String, Value>) {
    let s = |v: Option<&Value>| v.and_then(|x| x.as_str()).unwrap_or("").to_string();
    // flow_id -> [(domain key, domain id, domain label, depth, def domain_id, grouphint)].
    let mut copies: std::collections::HashMap<String, Vec<FlowCopy>> = std::collections::HashMap::new();
    for (key, dom) in domains.iter() {
        for f in dom.get("flows").and_then(|v| v.as_array()).into_iter().flatten() {
            let fid = match f.get("flow_id") {
                Some(Value::String(x)) => x.clone(),
                Some(other) => py_json_dumps(other, None),
                None => continue,
            };
            copies.entry(fid).or_default().push((
                key.clone(),
                s(dom.get("id")),
                s(dom.get("label")),
                f.get("_depth").and_then(|v| v.as_u64()).unwrap_or(0),
                s(f.get("_def_domain_id")),
                s(f.get("grouphint")),
            ));
        }
    }
    let ns = |u: &str| (u.len() == 36 && u.as_bytes().get(23) == Some(&b'-')).then(|| u[..24].to_lowercase());
    let mut home: std::collections::HashMap<String, (String, Vec<String>)> = std::collections::HashMap::new();
    for (fid, c) in &copies {
        let pick = ns(fid)
            .and_then(|n| c.iter().find(|d| ns(&d.1).as_deref() == Some(n.as_str()) && d.1 != *fid))
            .or_else(|| {
                let named: Vec<_> = c
                    .iter()
                    .filter(|d| c.iter().any(|o| (!o.4.is_empty() && o.4 == d.1) || (!o.5.is_empty() && o.5 == d.2)))
                    .collect();
                (named.len() == 1).then(|| named[0])
            })
            .or_else(|| c.iter().min_by(|a, b| a.3.cmp(&b.3).then_with(|| a.0.cmp(&b.0))))
            .map(|d| d.0.clone())
            .unwrap_or_default();
        let others = c.iter().filter(|d| d.0 != pick).map(|d| d.2.clone()).collect();
        home.insert(fid.clone(), (pick, others));
    }
    for (key, dom) in domains.iter_mut() {
        let Some(Value::Array(flows)) = dom.get_mut("flows") else { continue };
        for f in flows.iter_mut() {
            let Some(o) = f.as_object_mut() else { continue };
            o.remove("_def_domain_id");
            o.remove("_depth");
            let fid = match o.get("flow_id") {
                Some(Value::String(x)) => x.clone(),
                Some(other) => py_json_dumps(other, None),
                None => continue,
            };
            let Some((h, others)) = home.get(&fid) else { continue };
            o.insert("home".into(), json!(h == key));
            if h == key {
                if !others.is_empty() {
                    o.insert("also_in".into(), json!(others));
                }
            } else {
                o.insert("home_domain".into(), json!(h));
            }
        }
    }
}

/// Gives true while a writer holds the lock on a flow's `data` file. This TAP counts too, because flock is per open
/// file.
///
/// Why: libmxl and mxl-info show a flow as Active in this way, and the pages must agree with them.
fn writer_holds_lock(data: &Path) -> bool {
    let Ok(f) = OpenOptions::new().read(true).open(data) else { return false };
    if wbs_sys::try_lock_exclusive(&f) {
        wbs_sys::unlock(&f);
        false
    } else {
        true
    }
}

impl MxlEngine {
    /// Scans all domains under the shm base, nested domains too. Gives
    /// {domain_label: {id, label, path, description?, flows: [flow_def + domain_label, domain_id, folder, path, flow_id]}}.
    ///
    /// Why: GET /api/mxl and the pickers list every flow on this machine, from all writers.
    pub fn scan_all_domains(&self) -> Value {
        let mut domains = Map::new();
        let base = Path::new(&self.inner.base);
        if !is_dir(base) {
            return Value::Object(domains);
        }
        // Walk every domain under base, nested domains too (base/<domain>/<domain>/…, at most 4 levels). CBC
        // containers mount domain_1 as their MXL root. Thus a domain that they select (for example Ward-Beck Test
        // Signals) is in /dev/shm/mxl/domain_1/domain-wbs-test-signals/. Domains with the same label merge (each
        // flow id one time).
        let mut queue: Vec<(std::path::PathBuf, String, usize)> =
            list_dir(base).into_iter().map(|e| (base.join(&e), e, 0)).collect();
        while let Some((dom_path, entry, depth)) = queue.pop() {
            if !is_dir(&dom_path) || entry.ends_with(".mxl-flow") {
                continue;
            }
            if depth < 4 {
                for sub in list_dir(&dom_path) {
                    let sp = dom_path.join(&sub);
                    if !sub.ends_with(".mxl-flow") && is_dir(&sp) {
                        queue.insert(0, (sp, sub, depth + 1));
                    }
                }
            }
            let dom_path_s = dom_path.to_string_lossy().into_owned();
            let mut meta = Map::new();
            meta.insert("id".into(), json!(entry));
            meta.insert("label".into(), json!(entry));
            meta.insert("path".into(), json!(dom_path_s));
            meta.insert("flows".into(), json!([]));
            let ddp = dom_path.join("domain_def.json");
            if is_file(&ddp) {
                if let Some(Value::Object(d)) = read_json_file(&ddp) {
                    meta.insert("id".into(), d.get("id").cloned().unwrap_or_else(|| json!(entry)));
                    meta.insert("label".into(), d.get("label").cloned().unwrap_or_else(|| json!(entry)));
                    meta.insert("description".into(), d.get("description").cloned().unwrap_or_else(|| json!("")));
                }
            }
            let mut flows = Vec::new();
            for item in list_dir(&dom_path) {
                let item_path = dom_path.join(&item);
                if !is_dir(&item_path) {
                    continue;
                }
                let fdp = item_path.join("flow_def.json");
                if !is_file(&fdp) {
                    continue;
                }
                if let Some(Value::Object(mut fdef)) = read_json_file(&fdp) {
                    // The domain that the flow_def itself names, for mark_home_domains (removed after).
                    let own = fdef.get("domain_id").cloned().unwrap_or(Value::Null);
                    fdef.insert("_def_domain_id".into(), own);
                    fdef.insert("_depth".into(), json!(depth));
                    fdef.insert("domain_label".into(), meta["label"].clone());
                    fdef.insert("domain_id".into(), meta["id"].clone());
                    fdef.insert("folder".into(), json!(item));
                    fdef.insert("path".into(), json!(item_path.to_string_lossy()));
                    // The MXL convention: a flow is Active while its writer holds the lock on `data`.
                    fdef.insert("active".into(), json!(writer_holds_lock(&item_path.join("data"))));
                    // When the writer made the flow (folder birth time, else flow_def.json mtime), and its age.
                    if let Some(t) = flow_started_at(&item_path) {
                        fdef.insert("started_at".into(), f64v(py_round(t, 3)));
                        fdef.insert("age_sec".into(), f64v(shown_age((util::now_f64() - t).max(0.0))));
                    }
                    let fid = [fdef.get("id"), fdef.get("flow_id")]
                        .into_iter()
                        .flatten()
                        .find(|v| truthy(v))
                        .cloned()
                        .unwrap_or_else(|| json!(item.replace(".mxl-flow", "")));
                    fdef.insert("flow_id".into(), fid);
                    flows.push(Value::Object(fdef));
                }
            }
            if flows.is_empty() && !is_file(&ddp) {
                continue; // A plain folder, not a domain.
            }
            let key = match &meta["label"] {
                Value::String(s) => s.clone(),
                other => py_json_dumps(other, None),
            };
            if let Some(Value::Object(existing)) = domains.get_mut(&key) {
                if let Some(Value::Array(have)) = existing.get_mut("flows") {
                    for f in flows {
                        if !have.iter().any(|h| h.get("flow_id") == f.get("flow_id")) {
                            have.push(f);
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
    /// Why: rings on want (XTM.WBSps.ca#62). The DMF and the pickers must show every flow that this Tap declares,
    /// also before its first want, so that a user can pick it (the pick is the want).
    fn list_unborn(&self, domains: &mut Map<String, Value>) {
        for f in self.inner.flows.iter().chain(spitters::live_flows().iter()).filter(|f| !f.is_born()) {
            let dom_path = Path::new(&f.flow_dir).parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
            let key = domains
                .iter()
                .find(|(_, d)| d.get("path").and_then(|v| v.as_str()) == Some(dom_path.as_str()))
                .map(|(k, _)| k.clone())
                .unwrap_or_else(|| f.domain_id.clone());
            let dom = domains.entry(key).or_insert_with(|| {
                json!({"id": f.domain_id, "label": f.domain_id, "path": dom_path, "flows": []})
            });
            let (dom_id, dom_label) = (dom["id"].clone(), dom["label"].clone());
            let Some(list) = dom.get_mut("flows").and_then(|v| v.as_array_mut()) else { continue };
            if list.iter().any(|x| x.get("flow_id").and_then(|v| v.as_str()) == Some(f.flow_id.as_str())) {
                continue;
            }
            let mut def = f.flow_def();
            if let Some(o) = def.as_object_mut() {
                o.insert("_def_domain_id".into(), json!(f.domain_id));
                o.insert("_depth".into(), json!(0));
                o.insert("domain_label".into(), dom_label);
                o.insert("domain_id".into(), dom_id);
                o.insert("folder".into(), json!(f.flow_id));
                o.insert("path".into(), json!(f.flow_dir));
                o.insert("active".into(), json!(false));
                o.insert("born".into(), json!(false));
                o.remove("created_at_tai_ns");
            }
            list.push(def);
        }
    }

    /// Gives a flow of any other domain (the CBC MXL continuous layout). The ring length and the batch size come
    /// from its `data` header, the rest from flow_def.json. The result stays in a cache for 5 s for each flow id.
    ///
    /// Why: the receivers and the modules read flows of other writers (`Locate::external_flow`).
    pub fn external_flow(&self, flow_id: &str) -> Option<ExtFlow> {
        {
            let c = self.inner.external_flows.lock().unwrap();
            if let Some((at, f)) = c.get(flow_id) {
                // Look up again a flow that its writer removed. Its ring can be different when it comes back.
                // A listed, unborn flow of another process (no ring yet) stays 1 s.
                let born = f.exists();
                // A ring that its writer made again with another shape (an unborn listing at 48 kHz born at 88.2 kHz)
                // is looked up again: a reader with the old shape jumps at each wrap (Ward-Beck-Audio-Tap#62).
                let fresh = !born || f.ring_unchanged();
                if fresh && util::now_f64() - at < 5.0 && (born || (util::now_f64() - at < 1.0 && f.listed())) {
                    if !born {
                        // A look for the facts may have found it first: a reader still asks for its ring.
                        wbs_mxl::want_remote(flow_id);
                    }
                    return Some(f.clone());
                }
            }
        }
        // A flow that was not found (or not born) in the last second is not looked up again: a split Tap lists many
        // unborn flows, and each look walks every domain (the AES67 adopt asks each one, docs/PROCESSES.md).
        static MISSES: std::sync::Mutex<Option<std::collections::HashMap<String, f64>>> = std::sync::Mutex::new(None);
        let now = util::now_f64();
        let split = wbs_mxl::rings_listed(); // Only a split Tap lists flows of other processes.
        if split && MISSES.lock().unwrap().as_ref().and_then(|m| m.get(flow_id)).is_some_and(|t| now - t < 1.0) {
            return None;
        }
        let found = self.find_external_flow(flow_id);
        let mut m = MISSES.lock().unwrap();
        let m = m.get_or_insert_with(Default::default);
        if found.is_none() && split {
            if m.len() > 4096 {
                m.clear();
            }
            m.insert(flow_id.to_string(), now);
        } else {
            m.remove(flow_id);
        }
        found
    }

    /// Looks up the flow of `external_flow` (no cache). Why: `external_flow` keeps its hits and misses.
    fn find_external_flow(&self, flow_id: &str) -> Option<ExtFlow> {
        let t = self.find_external(flow_id)?;
        let dir = std::path::PathBuf::from(t.get("path")?.as_str()?);
        // A Ward-Beck ring of another process of the Tap (one process per rack, docs/PROCESSES.md).
        if !dir.join("data").exists() {
            let label = t.get("label").and_then(|v| v.as_str()).unwrap_or(flow_id);
            let dom = t.get("domain_label").and_then(|v| v.as_str()).unwrap_or("");
            let f = match ExtFlow::native(flow_id, label, dom, dir.clone()) {
                Some(f) => f,
                None => {
                    // Listed but unborn (a split Tap): ask its writer's process for its ring (wbs_mxl birth.rs), and
                    // give its facts from the listing meanwhile.
                    let def: Value = std::fs::read(dir.join("flow_def.json")).ok().and_then(|b| serde_json::from_slice(&b).ok())?;
                    let f = ExtFlow::unborn(flow_id, &def, dom, dir)?;
                    wbs_mxl::want_remote(flow_id);
                    f
                }
            };
            self.inner.external_flows.lock().unwrap().insert(flow_id.to_string(), (util::now_f64(), f.clone()));
            return Some(f);
        }
        let mut hdr = vec![0u8; 0x90];
        File::open(dir.join("data")).ok()?.read_exact(&mut hdr).ok()?;
        let u32_at = |o: usize| u32::from_le_bytes([hdr[o], hdr[o + 1], hdr[o + 2], hdr[o + 3]]) as usize;
        let num = |v: Option<&Value>| v.and_then(|x| x.as_u64().or_else(|| x.get("numerator").and_then(|n| n.as_u64())));
        let channel_count = num(t.get("channel_count")).map(|n| n as usize).unwrap_or_else(|| u32_at(0x88)).max(1);
        let f = ExtFlow {
            flow_id: flow_id.to_string(),
            label: t.get("label").and_then(|v| v.as_str()).unwrap_or(flow_id).to_string(),
            domain_id: t.get("domain_label").and_then(|v| v.as_str()).unwrap_or("").to_string(),
            channel_count,
            sample_rate: num(t.get("sample_rate")).unwrap_or(48000) as u32,
            quantum: u32_at(0x30).clamp(1, 48000),
            buffer_length: u32_at(0x8C),
            dir,
        };
        if f.buffer_length == 0 {
            return None;
        }
        self.inner.external_flows.lock().unwrap().insert(flow_id.to_string(), (util::now_f64(), f.clone()));
        Some(f)
    }

    /// Finds the flow_def of a flow by its flow_id, id or folder name, in the scan. The home copy wins; else any
    /// copy.
    ///
    /// Why: `external_flow` and the readouts must find a flow of another writer.
    pub(crate) fn find_external(&self, flow_id: &str) -> Option<Value> {
        let mut other_copy = None; // A copy outside the flow's home domain, when there is no home copy.
        // One walk of the domains serves the look-ups of 1 s. Why: a split Tap lists hundreds of flows of its other
        // processes, and a caller that asks each one (the AES67 adopt) walked every domain for each (docs/PROCESSES.md).
        static SCAN: std::sync::Mutex<Option<(f64, String, std::sync::Arc<Value>)>> = std::sync::Mutex::new(None);
        let now = util::now_f64();
        let scan = if wbs_mxl::rings_listed() {
            let mut g = SCAN.lock().unwrap();
            match g.as_ref() {
                Some((t, b, v)) if now - t < 1.0 && *b == self.inner.base => v.clone(),
                _ => {
                    let v = std::sync::Arc::new(self.scan_all_domains());
                    *g = Some((now, self.inner.base.clone(), v.clone()));
                    v
                }
            }
        } else {
            std::sync::Arc::new(self.scan_all_domains())
        };
        if let Value::Object(domains) = &*scan {
            for dom in domains.values() {
                if let Some(Value::Array(flows)) = dom.get("flows") {
                    for f in flows {
                        let hit = ["flow_id", "id", "folder"]
                            .iter()
                            .any(|k| f.get(*k).and_then(|v| v.as_str()) == Some(flow_id));
                        if hit && f.get("home") != Some(&Value::Bool(false)) {
                            return Some(f.clone());
                        }
                        if hit && other_copy.is_none() {
                            other_copy = Some(f.clone());
                        }
                    }
                }
            }
        }
        other_copy
    }
}
