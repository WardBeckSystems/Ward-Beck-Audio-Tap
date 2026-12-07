// Copyright (c) 2016 Tony Kuzub. All rights reserved. Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). Distribution and reuse, in part or in any form, is strictly frowned upon; usage and permissions: 1@like.audio
//! DISTRIBUTION (the XTM's DISTRIBUTION tab): distribution amplifiers for streams. A DA takes one stream, any width
//! (1 … 64 channels: a SAP or RAVENNA stream heard on the network, or one of this Tap's own transmitters), and makes
//! eight outputs of it (user, 2026-12-04: "takes in a single n channel wide stream and makes n copies … so 8 outs …
//! with new names … they are really the same stream … but with new SDPs over top of them").
//!
//! So no audio is copied: each output is the source's SDP announced again (the wrapped pseudo devices of lib.rs),
//! the same c= group and m= port, with
//!   s=  the output's own name (default "<source> <n>"; named by the user)
//!   o=  its own session id, so a receiver sees eight sessions, not one
//!   i=  the source's i=, then "Distributed by DA.2 OUT 3 from <source>"
//! on SAP and / or RAVENNA and / or NMOS (the DA's three keys). An output is never a "double" of its own source (that
//! is the point); a RAVENNA name taken by someone else still is. When the source's SDP changes, its outputs are
//! announced again; when the source is gone, they are withdrawn.
//!
//! GET  /api/dist                 {das: {DA: {…, outs: [8]}}, sources: [...], outs: 8}
//! POST /api/dist {id, from?: <source key> | "", sap?, ravenna?, nmos?}
//!                {id, out: 1…8, name?: text ("" = the default), on?: bool}
//! Ids are DA, DA.2 … DA.99 (the rack: DA … DA.10). Kept in discovery.json ("dist").

use super::*;
use std::collections::BTreeMap;

/// Outputs per DA.
pub const OUTS: usize = 8;
/// The DISTRIBUTION rack: ten DAs.
pub const RACK: [&str; 10] = ["DA", "DA.2", "DA.3", "DA.4", "DA.5", "DA.6", "DA.7", "DA.8", "DA.9", "DA.10"];

#[derive(Clone, Debug, PartialEq)]
pub struct Da {
    /// a wild key ("sap:…", "ravenna:…") or "mine:<flow id>"; "" nothing
    pub from: String,
    /// the source's name when last heard (shown while it is gone)
    pub from_name: String,
    pub sap: bool,
    pub ravenna: bool,
    pub nmos: bool,
    /// each output's own name ("" = the default)
    pub names: [String; OUTS],
    pub on: [bool; OUTS],
    pub error: Option<String>,
}

impl Default for Da {
    fn default() -> Da {
        Da { from: String::new(), from_name: String::new(), sap: true, ravenna: false, nmos: false, names: Default::default(), on: [true; OUTS], error: None }
    }
}

/// DA, DA.2 … DA.99.
pub fn valid_id(id: &str) -> bool {
    let mut p = id.split('.');
    p.next() == Some("DA") && p.next().is_none_or(|n| n.parse::<u32>().is_ok_and(|n| (2..100).contains(&n))) && p.next().is_none()
}

/// The wrapped stream an output is: "DA.2/3".
pub fn wrap_id(id: &str, k: usize) -> String {
    format!("{id}/{}", k + 1)
}

/// An output's default name.
pub fn default_name(src: &str, k: usize) -> String {
    format!("{} {}", if src.is_empty() { "OUT" } else { src }, k + 1)
}

/// What a DA can take: (key, name, protocol, SDP).
pub struct Source {
    pub key: String,
    pub name: String,
    pub protocol: &'static str,
    pub sdp: String,
}

/// This Tap's own transmitters with their SDPs. Takes the aes67 app's lock: call it without the state lock.
pub fn mine_sources() -> Vec<Source> {
    let st = services::aes67().status();
    st["transmitters"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|t| {
                    Some(Source {
                        key: format!("mine:{}", t["flow_id"].as_str()?),
                        name: t["name"].as_str().unwrap_or_default().to_string(),
                        protocol: "mine",
                        sdp: t["sdp"].as_str().filter(|s| !s.is_empty())?.to_string(),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Every stream a DA can take: the network's (with an SDP), then this Tap's own.
pub(crate) fn sources(st: &State, mine: Vec<Source>) -> Vec<Source> {
    let mut v: Vec<Source> = st
        .wild
        .iter()
        .filter_map(|w| Some(Source { key: w.key.clone(), name: w.name.clone(), protocol: w.protocol, sdp: w.sdp.clone()? }))
        .collect();
    v.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then(a.protocol.cmp(b.protocol)));
    v.extend(mine);
    v
}

/// The source's SDP over again, as output `k` of DA `id`: its own session id, the distribution in i=, then named.
pub fn copy_sdp(src: &str, src_name: &str, id: &str, k: usize, name: &str) -> String {
    let h = sdp::homogenize(src);
    let sess = sdp::fnv(&format!("{}:{}", host_name(), wrap_id(id, k)));
    let first_m = h.lines().position(|l| l.starts_with("m=")).unwrap_or(usize::MAX);
    let tag = format!("Distributed by {id} OUT {} from {src_name}", k + 1);
    let mut had_i = false;
    let mut out: Vec<String> = h
        .lines()
        .enumerate()
        .map(|(n, l)| {
            if let Some(o) = l.strip_prefix("o=") {
                let mut p: Vec<&str> = o.split(' ').collect();
                let s = sess.to_string();
                if p.len() >= 2 {
                    p[1] = &s;
                }
                format!("o={}", p.join(" "))
            } else if l.starts_with("i=") && n < first_m && !had_i {
                had_i = true;
                format!("{l} · {tag}")
            } else {
                l.to_string()
            }
        })
        .collect();
    if !had_i {
        out.push(format!("i={tag}")); // homogenize puts it after s=, before the media
        let m = out.iter().position(|l| l.starts_with("m=")).unwrap_or(out.len());
        let i = out.pop().unwrap();
        out.insert(m, i);
    }
    add_path_step(&mut out, src_name, &tag);
    sdp::rename(&out.join("\r\n"), name)
}

/// The signal path (a=x-wbs-path / a=x-wbs-step, as the Tap's transmitters write it) carried on with the DA: the
/// source's path, then this copy. A source without one (heard on the network) starts the path where it was received.
fn add_path_step(out: &mut Vec<String>, src_name: &str, tag: &str) {
    let first_m = out.iter().position(|l| l.starts_with("m=")).unwrap_or(out.len());
    let mut steps: Vec<String> = Vec::new();
    match out[..first_m].iter().position(|l| l.starts_with("a=x-wbs-path:")) {
        Some(p) => out[p].push_str(&format!(" → {tag}")),
        None => {
            let group = out.iter().find_map(|l| l.strip_prefix("c=IN IP4 ")).map(|c| c.split('/').next().unwrap_or(c).to_string()).unwrap_or_default();
            let port = out.iter().find_map(|l| l.strip_prefix("m=audio ")).and_then(|m| m.split(' ').next()).unwrap_or("").to_string();
            let rx = format!("Received: AES67 stream \"{src_name}\" at {group}:{port}");
            out.insert(first_m, format!("a=x-wbs-path:{rx} → {tag}"));
            steps.push(rx);
        }
    }
    steps.push(tag.to_string());
    let first_m = out.iter().position(|l| l.starts_with("m=")).unwrap_or(out.len());
    let last = out[..first_m].iter().rposition(|l| l.starts_with("a=x-wbs-step:") || l.starts_with("a=x-wbs-path:")).unwrap_or(first_m);
    let n = out[..first_m].iter().filter(|l| l.starts_with("a=x-wbs-step:")).count();
    for (k, st) in steps.into_iter().enumerate() {
        out.insert(last + 1 + k, format!("a=x-wbs-step:{} {st}", n + k + 1));
    }
}

/// Bring the DAs' wrapped streams in line with the DAs and their sources: made, renamed, re-announced, withdrawn.
/// `ready`: past the start-up SAP wait (only then is anything put on the wire).
pub(crate) fn sync(st: &mut State, mine: Vec<Source>, ready: bool) {
    let srcs = sources(st, mine);
    let ids: Vec<String> = st.das.keys().cloned().collect();
    for id in ids {
        let da = st.das[&id].clone();
        let src = srcs.iter().find(|s| !da.from.is_empty() && s.key == da.from);
        let err = match src {
            None if !da.from.is_empty() => Some(format!("{} is not heard", if da.from_name.is_empty() { &da.from } else { &da.from_name })),
            _ => None,
        };
        if let Some(s) = src {
            if s.name != da.from_name {
                st.das.get_mut(&id).unwrap().from_name = s.name.clone();
            }
        }
        st.das.get_mut(&id).unwrap().error = err;
        for k in 0..OUTS {
            let wid = wrap_id(&id, k);
            let pos = st.wrapped.iter().position(|w| w.id == wid);
            let Some(s) = src.filter(|_| da.on[k]) else {
                if let Some(i) = pos {
                    remove_wrapped(st, i);
                }
                continue;
            };
            let want = if da.names[k].is_empty() { default_name(&s.name, k) } else { da.names[k].clone() };
            let name = unique_name(st, &want, Some(&wid));
            let i = match pos {
                Some(i) => i,
                None => {
                    st.wrapped.push(Wrapped {
                        id: wid.clone(),
                        name: name.clone(),
                        from: da.from.clone(),
                        rtsp_source: None,
                        sdp: copy_sdp(&s.sdp, &s.name, &id, k, &name),
                        sap: false,
                        ravenna: false,
                        nmos: false,
                        nmos_at: now_f64(),
                        auto: false,
                        version: 0,
                        mdns: None,
                        sap_sent: false,
                        dup: None,
                        error: None,
                        dist: Some(id.clone()),
                    });
                    event(st, format!("{id} OUT {}: {name} (the stream of {})", k + 1, s.name));
                    st.wrapped.len() - 1
                }
            };
            if st.wrapped[i].name != name {
                // a new name is a new announcement: the old one withdrawn first
                set_announce(st, i, Some(false), Some(false));
                st.wrapped[i].name = name.clone();
                st.wrapped[i].version = st.wrapped[i].version.wrapping_add(1);
                st.wrapped[i].nmos_at = now_f64();
            }
            let sdp_now = copy_sdp(&s.sdp, &s.name, &id, k, &name);
            if st.wrapped[i].sdp != sdp_now {
                // the source changed: the SAP announcement goes again under a new version (RTSP serves the new one)
                if st.wrapped[i].sap_sent {
                    let w = st.wrapped[i].clone();
                    send_sap(&w, true);
                    st.wrapped[i].sap_sent = false;
                }
                st.wrapped[i].sdp = sdp_now;
                st.wrapped[i].version = st.wrapped[i].version.wrapping_add(1);
                st.wrapped[i].nmos_at = now_f64();
                st.wrapped[i].from = da.from.clone();
            }
            st.wrapped[i].sap = da.sap;
            st.wrapped[i].ravenna = da.ravenna;
            if ready {
                reconcile(st, i);
                set_nmos(st, i, da.nmos);
            }
        }
    }
}

fn out_json(st: &State, id: &str, da: &Da, k: usize) -> Value {
    let wid = wrap_id(id, k);
    let w = st.wrapped.iter().find(|w| w.id == wid);
    json!({
        "out": k + 1,
        "name": w.map(|w| w.name.clone()).unwrap_or_else(|| if da.names[k].is_empty() { default_name(&da.from_name, k) } else { da.names[k].clone() }),
        "named": !da.names[k].is_empty(),
        "on": da.on[k],
        "on_sap": w.is_some_and(|w| w.sap_sent),
        "on_ravenna": w.is_some_and(|w| w.mdns.is_some()),
        "on_nmos": w.is_some_and(|w| w.nmos && nmos::live()),
        "double": w.and_then(|w| w.dup.clone()),
        "error": w.and_then(|w| w.error.clone()),
        "sdp": w.map(|w| w.sdp.clone()),
    })
}

/// GET /api/dist
pub fn status() -> Value {
    let mine = mine_sources();
    let st = state();
    let srcs = sources(&st, mine);
    let mut das = Map::new();
    let fresh = Da::default();
    let mut ids: Vec<String> = RACK.iter().map(|s| s.to_string()).collect();
    ids.extend(st.das.keys().filter(|k| !RACK.contains(&k.as_str())).cloned());
    for id in ids {
        let da = st.das.get(&id).unwrap_or(&fresh);
        let src = srcs.iter().find(|s| !da.from.is_empty() && s.key == da.from);
        let f = src.map(|s| sdp::facts(&s.sdp)).unwrap_or_default();
        das.insert(
            id.clone(),
            json!({
                "id": id, "from": da.from, "from_name": da.from_name, "heard": src.is_some(),
                "protocol": src.map(|s| s.protocol),
                "multicast_ip": f.group, "port": f.port, "encoding": f.encoding, "sample_rate": f.sample_rate, "channels": f.channels,
                "sap": da.sap, "ravenna": da.ravenna, "nmos": da.nmos, "error": da.error,
                "outs": (0..OUTS).map(|k| out_json(&st, &id, da, k)).collect::<Vec<_>>(),
            }),
        );
    }
    json!({
        "das": das,
        "outs": OUTS,
        "sources": srcs.iter().map(|s| {
            let f = sdp::facts(&s.sdp);
            json!({"key": s.key, "name": s.name, "protocol": s.protocol, "multicast_ip": f.group, "port": f.port, "channels": f.channels, "sample_rate": f.sample_rate})
        }).collect::<Vec<_>>(),
        "dry_run": dry_run(),
    })
}

/// POST /api/dist
pub fn control(body: &Map<String, Value>) -> Result<Value, String> {
    let id = body.get("id").and_then(Value::as_str).ok_or("id is missing")?.to_string();
    if !valid_id(&id) {
        return Err(format!("no DA '{id}' (DA, DA.2 … DA.99)"));
    }
    let b = |k: &str| body.get(k).and_then(Value::as_bool);
    let mine = mine_sources();
    {
        let mut st = state();
        let mut da = st.das.get(&id).cloned().unwrap_or_default();
        if let Some(f) = body.get("from") {
            let f = f.as_str().unwrap_or_default().trim().to_string();
            if !f.is_empty() {
                let src = sources(&st, mine.iter().map(|s| Source { key: s.key.clone(), name: s.name.clone(), protocol: s.protocol, sdp: s.sdp.clone() }).collect())
                    .into_iter()
                    .find(|s| s.key == f)
                    .ok_or_else(|| format!("no stream {f}"))?;
                da.from_name = src.name;
            } else {
                da.from_name.clear();
            }
            da.from = f;
        }
        for (k, v) in [("sap", &mut da.sap), ("ravenna", &mut da.ravenna), ("nmos", &mut da.nmos)] {
            if let Some(x) = b(k) {
                *v = x;
            }
        }
        if let Some(o) = body.get("out") {
            let k = o.as_u64().filter(|k| (1..=OUTS as u64).contains(k)).ok_or(format!("out must be 1 … {OUTS}"))? as usize - 1;
            if let Some(n) = body.get("name") {
                da.names[k] = n.as_str().and_then(clean_name).unwrap_or_default();
            }
            if let Some(on) = b("on") {
                da.on[k] = on;
            }
        }
        st.das.insert(id.clone(), da);
        let ready = started().is_some_and(|t| now_f64() - t >= SAP_WAIT);
        sync(&mut st, mine, ready);
        save(&st);
    }
    Ok(status()["das"][&id].clone())
}

/// The DAs as saved.
pub fn load(v: &Value) -> BTreeMap<String, Da> {
    let mut m = BTreeMap::new();
    let Some(o) = v.as_object() else { return m };
    for (id, d) in o {
        if !valid_id(id) {
            continue;
        }
        let s = |k: &str| d[k].as_str().unwrap_or_default().to_string();
        let mut da = Da { from: s("from"), from_name: s("from_name"), sap: d["sap"].as_bool().unwrap_or(true), ravenna: d["ravenna"].as_bool().unwrap_or(false), nmos: d["nmos"].as_bool().unwrap_or(false), ..Da::default() };
        for k in 0..OUTS {
            da.names[k] = d["names"][k].as_str().unwrap_or_default().to_string();
            da.on[k] = d["on"][k].as_bool().unwrap_or(true);
        }
        m.insert(id.clone(), da);
    }
    m
}

pub fn save_json(das: &BTreeMap<String, Da>) -> Value {
    Value::Object(
        das.iter()
            .map(|(id, d)| (id.clone(), json!({"from": d.from, "from_name": d.from_name, "sap": d.sap, "ravenna": d.ravenna, "nmos": d.nmos, "names": d.names, "on": d.on})))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const SRC: &str = "v=0\r\no=- 1234 7 IN IP4 10.0.0.9\r\ns=32ME STREAM\r\ni=Source: desk\r\nc=IN IP4 239.1.1.1/32\r\nt=0 0\r\nm=audio 5004 RTP/AVP 97\r\ni=media info\r\na=rtpmap:97 L24/48000/8\r\n";

    #[test]
    fn ids() {
        assert!(valid_id("DA") && valid_id("DA.10") && valid_id("DA.99"));
        assert!(!valid_id("DA.1") && !valid_id("DB") && !valid_id("DA.2.3") && !valid_id("DA.100"));
        assert_eq!(wrap_id("DA.2", 2), "DA.2/3");
        assert_eq!(default_name("32ME STREAM", 0), "32ME STREAM 1");
    }

    #[test]
    fn same_stream_new_sdp() {
        let a = copy_sdp(SRC, "32ME STREAM", "DA", 0, "STUDIO A");
        let b = copy_sdp(SRC, "32ME STREAM", "DA", 1, "STUDIO B");
        // the same stream
        for c in [&a, &b] {
            let f = sdp::facts(c);
            assert_eq!((f.group.as_deref(), f.port, f.channels), (Some("239.1.1.1"), Some(5004), Some(8)));
        }
        // its own name, its own session, the distribution said in the session i= (the media i= untouched)
        assert_eq!(sdp::field(&a, "s"), Some("STUDIO A"));
        assert_ne!(sdp::field(&a, "o"), sdp::field(SRC, "o"));
        assert_ne!(sdp::field(&a, "o"), sdp::field(&b, "o"));
        assert!(sdp::field(&a, "o").unwrap().ends_with(" 7 IN IP4 10.0.0.9"));
        assert_eq!(sdp::field(&a, "i"), Some("Source: desk · Distributed by DA OUT 1 from 32ME STREAM"));
        assert!(a.contains("i=media info"));
        // no session i= in the source: one is made, before the media
        let bare = SRC.replace("i=Source: desk\r\n", "");
        let c = copy_sdp(&bare, "32ME STREAM", "DA.3", 7, "X");
        assert_eq!(sdp::field(&c, "i"), Some("Distributed by DA.3 OUT 8 from 32ME STREAM"));
        assert!(c.find("i=Distributed").unwrap() < c.find("m=").unwrap());
        // the path: a wild source starts where it was received, then the copy
        assert!(a.contains("a=x-wbs-path:Received: AES67 stream \"32ME STREAM\" at 239.1.1.1:5004 → Distributed by DA OUT 1"), "{a}");
        assert!(a.contains("a=x-wbs-step:1 Received: AES67 stream \"32ME STREAM\" at 239.1.1.1:5004\r\na=x-wbs-step:2 Distributed by DA OUT 1"), "{a}");
        // a source with a path: carried on
        let pathed = SRC.replace("t=0 0\r\n", "t=0 0\r\na=x-wbs-path:Tone → Sent\r\na=x-wbs-step:1 Tone\r\na=x-wbs-step:2 Sent\r\n");
        let d = copy_sdp(&pathed, "32ME STREAM", "DA.2", 2, "Out");
        assert!(d.contains("a=x-wbs-path:Tone → Sent → Distributed by DA.2 OUT 3"), "{d}");
        assert!(d.contains("a=x-wbs-step:2 Sent\r\na=x-wbs-step:3 Distributed by DA.2 OUT 3"), "{d}");
    }

    #[test]
    fn a_copy_is_not_a_double_of_its_source() {
        let src = Wild {
            key: "sap:10.0.0.9#0001".into(), protocol: "sap", name: "32ME STREAM".into(), origin_ip: "10.0.0.9".into(), port: None,
            sdp: Some(SRC.into()), rtsp: None, first_seen: 0.0, last_seen: 0.0, error: None,
        };
        let w = Wrapped {
            id: "DA/1".into(), name: "STUDIO A".into(), from: src.key.clone(), rtsp_source: None, sdp: copy_sdp(SRC, "32ME STREAM", "DA", 0, "STUDIO A"),
            sap: true, ravenna: true, nmos: false, nmos_at: 0.0, auto: false, version: 0, mdns: None, sap_sent: false, dup: None, error: None, dist: Some("DA".into()),
        };
        assert_eq!(doubles(&w, std::slice::from_ref(&src)), (None, None));
        // a RAVENNA name someone else has is still taken
        let mut r = src.clone();
        r.protocol = "ravenna";
        r.name = "STUDIO A".into();
        assert!(doubles(&w, &[r]).1.is_some());
    }

    #[test]
    fn saved_and_loaded() {
        let mut m = BTreeMap::new();
        let mut d = Da { from: "sap:x".into(), from_name: "X".into(), ravenna: true, ..Da::default() };
        d.names[2] = "STUDIO C".into();
        d.on[7] = false;
        m.insert("DA.4".to_string(), d);
        assert_eq!(load(&save_json(&m)), m);
    }
}
