// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The official MXL SDK at work: libmxl loaded once, an instance per domain, a samples reader per flow read, a
//! samples writer per flow copied. Every call is the SDK's own (MXL-SDK/rust/mxl over the C API).

use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use wbs_plugin::services::{self, FlowInfo};

type Api = Arc<mxl::MxlApi>;

struct Loaded {
    api: Option<Api>,
    path: String,
    error: String,
    version: String,
}

fn loaded() -> &'static Loaded {
    static L: OnceLock<Loaded> = OnceLock::new();
    L.get_or_init(|| {
        let mut tried = Vec::new();
        for p in candidates() {
            match mxl::load_api(&p) {
                Ok(api) => {
                    let version = mxl::get_version(&api).map(|v| v.full).unwrap_or_default();
                    let path = p.to_string_lossy().into_owned();
                    wbs_log::info("MXL", &format!("MXL SDK loaded: libmxl {version} ({path})"));
                    return Loaded { api: Some(api), path, error: String::new(), version };
                }
                Err(e) => tried.push(format!("{}: {e}", p.display())),
            }
        }
        let error = if tried.is_empty() { "no libmxl found".into() } else { tried.join("; ") };
        wbs_log::warn("MXL", &format!("MXL SDK not loaded ({error}); build it with linux/build-mxl-sdk.sh"));
        Loaded { api: None, path: String::new(), error, version: String::new() }
    })
}

/// Where libmxl may be: WBS_MXL_SO, the SDK's own build, beside the Tap, /opt/mxl/lib, the system's.
fn candidates() -> Vec<PathBuf> {
    let name = format!("{}mxl{}", std::env::consts::DLL_PREFIX, std::env::consts::DLL_SUFFIX);
    let mut c = Vec::new();
    if let Ok(p) = std::env::var("WBS_MXL_SO") {
        if !p.is_empty() {
            return vec![PathBuf::from(p)];
        }
    }
    c.push(mxl::config::get_mxl_so_path());
    if let Some(dir) = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)) {
        c.push(dir.join(&name));
        c.push(dir.join("lib").join(&name));
    }
    c.push(PathBuf::from("/opt/mxl/lib").join(&name));
    c.retain(|p| p.exists());
    c.push(PathBuf::from(name)); // the dynamic loader's own search
    c
}

pub fn api() -> Option<Api> {
    loaded().api.clone()
}

pub fn load_error() -> String {
    loaded().error.clone()
}

pub fn describe() -> Value {
    let l = loaded();
    json!({
        "loaded": l.api.is_some(),
        "version": l.version,
        "path": l.path,
        "error": l.error,
        "source": "github.com/dmf-mxl/mxl (MXL-SDK)",
    })
}

// ─── instances: one per domain folder ───

/// The MXL writer's history: 5 s, a 10 s ring (libmxl keeps twice the history), as the WBS engine's rings. libmxl
/// takes it from the domain's options.json (urn:x-mxl:option:history_duration/v1.0), not from the instance.
const HISTORY_NS: u64 = 5_000_000_000;

fn instance(domain_dir: &Path) -> Option<mxl::MxlInstance> {
    static I: OnceLock<Mutex<HashMap<PathBuf, mxl::MxlInstance>>> = OnceLock::new();
    let mut m = I.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
    if let Some(i) = m.get(domain_dir) {
        return Some(i.clone_handle());
    }
    match mxl::MxlInstance::new(api()?, &domain_dir.to_string_lossy(), "") {
        Ok(i) => {
            let h = i.clone_handle();
            m.insert(domain_dir.to_path_buf(), i);
            Some(h)
        }
        Err(e) => {
            wbs_log::warn("MXL", &format!("MXL SDK: no instance for {} ({e})", domain_dir.display()));
            None
        }
    }
}

trait CloneHandle {
    fn clone_handle(&self) -> Self;
}
impl CloneHandle for mxl::MxlInstance {
    fn clone_handle(&self) -> Self {
        self.clone()
    }
}

/// The domain folder holding `<flow_id>.mxl-flow` under the MXL root (two levels down at most).
fn domain_of(flow_id: &str) -> Option<PathBuf> {
    let want = format!("{flow_id}.mxl-flow");
    let root = PathBuf::from(wbs_common::shm_base());
    let mut dirs = vec![root];
    for _depth in 0..2 {
        let mut next = Vec::new();
        for d in dirs {
            if d.join(&want).is_dir() {
                return Some(d);
            }
            if let Ok(rd) = std::fs::read_dir(&d) {
                for e in rd.flatten() {
                    let p = e.path();
                    if p.is_dir() && p.extension().is_none_or(|x| x != "mxl-flow") {
                        next.push(p);
                    }
                }
            }
        }
        dirs = next;
    }
    None
}

// ─── the MXL reader ───

pub struct Reader {
    samples: Mutex<mxl::SamplesReader>,
    info: FlowInfo,
    opened: Instant,
}

impl Reader {
    pub fn info(&self) -> FlowInfo {
        self.info.clone()
    }

    /// The flow's head: the index after the last sample committed (libmxl's headIndex).
    pub fn head_index(&self) -> Option<u64> {
        let r = self.samples.lock().unwrap_or_else(|e| e.into_inner());
        r.get_runtime_info().ok().map(|i| i.headIndex)
    }

    /// The head as a ring position (headIndex modulo the ring), as the WBS reader gives it.
    pub fn write_head(&self) -> Option<usize> {
        Some((self.head_index()? % self.info.buffer_length as u64) as usize)
    }

    /// `count` samples a channel from ring position `start`: the ring position is put back on the index line
    /// (the head's index less its distance back to `start`) and read with mxlFlowReaderGetSamplesNonBlocking.
    /// What libmxl will not give (too old, not written yet) comes back silent, as the WBS reader's does.
    pub fn read_planar(&self, start: usize, count: usize) -> Vec<Vec<f32>> {
        let n = self.info.channel_count;
        let l = self.info.buffer_length as u64;
        let silent = || vec![vec![0.0f32; count]; n];
        let r = self.samples.lock().unwrap_or_else(|e| e.into_inner());
        let Ok(rt) = r.get_runtime_info() else { return silent() };
        let head = rt.headIndex;
        let back = ((head % l) + l - (start as u64 % l)) % l;
        let Some(first) = head.checked_sub(back) else { return silent() };
        let end = (first + count as u64).min(head);
        let got = end.saturating_sub(first) as usize;
        if got == 0 {
            return silent();
        }
        match r.get_samples_non_blocking(end, got) {
            Ok(data) => (0..n)
                .map(|ch| {
                    let mut out = Vec::with_capacity(count);
                    if let Ok((a, b)) = data.channel_data(ch) {
                        for bytes in [a, b] {
                            out.extend(bytes.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])));
                        }
                    }
                    out.resize(count, 0.0);
                    out
                })
                .collect(),
            Err(_) => silent(),
        }
    }
}

fn readers() -> &'static Mutex<HashMap<String, Arc<Reader>>> {
    static R: OnceLock<Mutex<HashMap<String, Arc<Reader>>>> = OnceLock::new();
    R.get_or_init(Default::default)
}

/// The MXL reader of a flow (opened on first use, looked up afresh after 5 s so a flow made again is followed).
pub fn reader(flow_id: &str) -> Option<Arc<Reader>> {
    {
        let m = readers().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(r) = m.get(flow_id) {
            if r.opened.elapsed() < Duration::from_secs(5) {
                return Some(r.clone());
            }
        }
    }
    let r = open_reader(flow_id).map(Arc::new);
    let mut m = readers().lock().unwrap_or_else(|e| e.into_inner());
    match &r {
        Some(r) => {
            m.insert(flow_id.to_string(), r.clone());
        }
        None => {
            m.remove(flow_id);
        }
    }
    r
}

fn open_reader(flow_id: &str) -> Option<Reader> {
    let dom = domain_of(flow_id)?;
    let inst = instance(&dom)?;
    let fr = inst.create_flow_reader(flow_id).ok()?;
    let info = fr.get_info().ok()?;
    let cont = *info.config.continuous().ok()?;
    let rate = info.config.common().grain_or_sample_rate();
    let label = std::fs::read_to_string(dom.join(format!("{flow_id}.mxl-flow")).join("flow_def.json"))
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .and_then(|v| v.get("label").and_then(|l| l.as_str()).map(str::to_string))
        .unwrap_or_else(|| flow_id.to_string());
    let samples = fr.to_samples_reader().ok()?;
    Some(Reader {
        samples: Mutex::new(samples),
        info: FlowInfo {
            flow_id: flow_id.to_string(),
            label,
            domain_id: dom.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            channel_count: cont.channelCount as usize,
            sample_rate: (rate.numerator / rate.denominator.max(1)) as u32,
            quantum: info.config.common().max_commit_batch_size_hint().max(1) as usize,
            buffer_length: cont.bufferLength as usize,
        },
        opened: Instant::now(),
    })
}

/// The same samples through both readers.
pub fn compare(flow_id: &str, count: usize) -> Value {
    let wbs = services::mxl();
    let Some(r) = reader(flow_id) else {
        return json!({"flow": flow_id, "error": format!("the MXL reader cannot open it ({})",
            if api().is_some() { "not an MXL flow on this machine" } else { "NO SDK" })});
    };
    let Some(wi) = wbs.flow_info(flow_id) else {
        return json!({"flow": flow_id, "error": "the WBS reader cannot open it"});
    };
    // the WBS reader itself (whichever reader is in play), then the MXL reader at the same ring position
    let wbs_head = wbs.wbs_write_head(flow_id);
    let mxl_head = r.write_head();
    let Some(head) = wbs_head.or(mxl_head) else { return json!({"flow": flow_id, "error": "no head"}) };
    let l = wi.buffer_length.max(1);
    let start = (head + l - count.min(l)) % l;
    let a = wbs.wbs_read_planar(flow_id, start, count);
    let b = r.read_planar(start, count);
    let mut max_diff = 0.0f32;
    let mut equal = 0usize;
    let mut total = 0usize;
    for (ca, cb) in a.iter().zip(b.iter()) {
        for (x, y) in ca.iter().zip(cb.iter()) {
            let d = (x - y).abs();
            max_diff = max_diff.max(d);
            equal += usize::from(d == 0.0);
            total += 1;
        }
    }
    let peak = |v: &Vec<Vec<f32>>| v.iter().flatten().fold(0.0f32, |m, x| m.max(x.abs()));
    json!({
        "flow": flow_id,
        "count": count,
        "start": start,
        "in_play": if crate::reader_in_play() { "MXL" } else { "WBS" },
        "wbs": {"head": wbs_head, "channels": a.len(), "peak": peak(&a), "buffer_length": wi.buffer_length},
        "mxl": {"head": mxl_head, "head_index": r.head_index(), "channels": b.len(), "peak": peak(&b),
                "buffer_length": r.info.buffer_length},
        "samples": total,
        "equal": equal,
        "max_diff": max_diff,
        "match": total > 0 && max_diff == 0.0,
    })
}

// ─── the MXL writer ───

/// One engine flow copied by the MXL writer.
struct Copy {
    wbs_id: String,
    mxl_id: String,
    label: String,
    writer: mxl::SamplesWriter,
    rate: u32,
    wbs_len: usize,
    last_pos: usize,
    next_index: u64,
    frames: u64,
    error: String,
}

#[derive(Clone)]
struct CopyShown {
    wbs_id: String,
    mxl_id: String,
    label: String,
    frames: u64,
    error: String,
}

fn shown() -> &'static Mutex<Vec<CopyShown>> {
    static S: OnceLock<Mutex<Vec<CopyShown>>> = OnceLock::new();
    S.get_or_init(Default::default)
}

pub fn writer_flows() -> Value {
    let s = shown().lock().unwrap_or_else(|e| e.into_inner());
    Value::Array(
        s.iter()
            .map(|c| json!({"from": c.wbs_id, "flow": c.mxl_id, "label": c.label, "frames": c.frames, "error": c.error}))
            .collect(),
    )
}

/// The MXL writer's flow id for a WBS flow: a fixed UUID from the WBS id (FNV-1a), "4d584c" ("MXL") first.
pub fn mxl_flow_id(wbs_id: &str) -> String {
    let h = |seed: u64| {
        wbs_id.bytes().fold(seed, |h, b| (h ^ b as u64).wrapping_mul(0x0000_0100_0000_01b3))
    };
    let (a, b) = (h(0xcbf2_9ce4_8422_2325), h(0x6c62_272e_07bb_0142));
    format!(
        "4d584c{:02x}-{:04x}-8{:03x}-{:04x}-{:012x}",
        (a >> 56) as u8,
        (a >> 40) as u16,
        (a >> 28) as u16 & 0x0fff,
        ((b >> 48) as u16 & 0x3fff) | 0x8000,
        b & 0xffff_ffff_ffff
    )
}

pub fn writer_switched(on: bool) {
    if !on {
        shown().lock().unwrap_or_else(|e| e.into_inner()).clear();
    }
}

pub fn start() {
    let _ = std::thread::Builder::new().name("mxl-sdk-writer".into()).spawn(writer_loop);
}

fn writer_loop() {
    let mut copies: Vec<Copy> = Vec::new();
    let mut last_scan = Instant::now() - Duration::from_secs(60);
    loop {
        std::thread::sleep(Duration::from_millis(10));
        if !crate::writer_on() {
            if !copies.is_empty() {
                copies.clear(); // the writers are released (the flows stay until garbage-collected)
                if let Some(i) = instance(&sdk_domain()) {
                    let _ = i.garbage_collect_flows();
                }
            }
            continue;
        }
        if last_scan.elapsed() > Duration::from_secs(2) {
            last_scan = Instant::now();
            rescan(&mut copies);
        }
        for c in copies.iter_mut() {
            copy_new(c);
        }
        let mut s = shown().lock().unwrap_or_else(|e| e.into_inner());
        *s = copies
            .iter()
            .map(|c| CopyShown {
                wbs_id: c.wbs_id.clone(),
                mxl_id: c.mxl_id.clone(),
                label: c.label.clone(),
                frames: c.frames,
                error: c.error.clone(),
            })
            .collect();
    }
}

/// Each WBS flow's head at the last look, for flows not copied yet.
fn idle_heads() -> &'static Mutex<HashMap<String, Option<usize>>> {
    static H: OnceLock<Mutex<HashMap<String, Option<usize>>>> = OnceLock::new();
    H.get_or_init(Default::default)
}

fn sdk_domain() -> PathBuf {
    PathBuf::from(wbs_common::shm_base()).join(crate::SDK_DOMAIN_DIR)
}

/// The engine's own flows (the WBS writer's): a copy for each new one, none for one gone.
fn rescan(copies: &mut Vec<Copy>) {
    let ids: Vec<String> = services::mxl().flow_ids().into_iter().filter(|id| crate::writer_copies(id)).collect();
    copies.retain(|c| ids.contains(&c.wbs_id));
    let dom = sdk_domain();
    let _ = std::fs::create_dir_all(&dom);
    let opts = dom.join("options.json");
    if !opts.exists() {
        let _ = std::fs::write(&opts, json!({"urn:x-mxl:option:history_duration/v1.0": HISTORY_NS}).to_string());
    }
    let Some(inst) = instance(&dom) else { return };
    // a flow is copied once its WBS writer is writing (its head moved since the last look): no copies of idle flows
    let mut heads = idle_heads().lock().unwrap_or_else(|e| e.into_inner());
    heads.retain(|k, _| ids.contains(k));
    for id in ids {
        if copies.iter().any(|c| c.wbs_id == id) {
            continue;
        }
        let head = services::mxl().write_head(&id);
        let moved = matches!((heads.insert(id.clone(), head), head), (Some(a), Some(b)) if a != Some(b));
        if !moved {
            continue;
        }
        let Some(fi) = services::mxl().flow_info(&id) else { continue };
        let mxl_id = mxl_flow_id(&id);
        let label = format!("{} · MXL", fi.label);
        let def = json!({
            "id": mxl_id,
            "description": format!("{} written by the MXL SDK writer (copy of WBS flow {id})", fi.label),
            "tags": {"urn:x-nmos:tag:grouphint/v1.0": ["Ward-Beck:MXL-SDK"]},
            "format": "urn:x-nmos:format:audio",
            "label": label,
            "parents": [],
            "media_type": "audio/float32",
            "sample_rate": {"numerator": fi.sample_rate, "denominator": 1},
            "channel_count": fi.channel_count,
            "bit_depth": 32,
        });
        match inst.create_flow_writer(&def.to_string(), None).and_then(|(w, _, _)| w.to_samples_writer()) {
            Ok(writer) => {
                let rate = mxl::Rational { numerator: fi.sample_rate as _, denominator: 1 };
                let now = inst.get_current_index(&rate);
                let pos = services::mxl().write_head(&id).unwrap_or(0);
                let l = fi.buffer_length.max(1) as u64;
                // the first index whose ring position is the WBS head's: the copy keeps the WBS flow's TAI place
                let next_index = now - ((now % l) + l - pos as u64 % l) % l;
                wbs_log::info("MXL", &format!("MXL writer: {} → {mxl_id}", fi.label));
                copies.push(Copy {
                    wbs_id: id,
                    mxl_id,
                    label,
                    writer,
                    rate: fi.sample_rate,
                    wbs_len: fi.buffer_length,
                    last_pos: pos,
                    next_index,
                    frames: 0,
                    error: String::new(),
                });
            }
            Err(e) => wbs_log::log_limited(
                wbs_log::Level::Warn,
                "MXL",
                &format!("mxl-sdk-create-{id}"),
                Duration::from_secs(60),
                &format!("MXL writer: cannot make a flow for {id} ({e})"),
            ),
        }
    }
}

/// What the WBS writer wrote since the last look, written again through libmxl at the matching index.
fn copy_new(c: &mut Copy) {
    let Some(pos) = services::mxl().write_head(&c.wbs_id) else { return };
    let l = c.wbs_len.max(1);
    let delta = (pos + l - c.last_pos) % l;
    if delta == 0 {
        return;
    }
    if delta > l / 2 || delta > c.rate as usize {
        // a jump (the writer restarted, or we fell behind): start again at the head
        c.next_index += delta as u64;
        c.last_pos = pos;
        return;
    }
    let chans = services::mxl().read_planar(&c.wbs_id, c.last_pos, delta);
    c.next_index += delta as u64;
    c.last_pos = pos;
    match c.writer.open_samples(c.next_index, delta) {
        Ok(mut access) => {
            for (ch, src) in chans.iter().enumerate().take(access.channels()) {
                if let Ok((a, b)) = access.channel_data_mut(ch) {
                    let mut it = src.iter();
                    for dst in [a, b] {
                        for w in dst.chunks_exact_mut(4) {
                            w.copy_from_slice(&it.next().copied().unwrap_or(0.0).to_le_bytes());
                        }
                    }
                }
            }
            match access.commit() {
                Ok(()) => {
                    c.frames += delta as u64;
                    c.error.clear();
                }
                Err(e) => c.error = format!("commit: {e}"),
            }
        }
        Err(e) => c.error = format!("open: {e}"),
    }
}
