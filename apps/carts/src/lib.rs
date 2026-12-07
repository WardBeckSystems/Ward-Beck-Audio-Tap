// Copyright (c) 2016 Tony Kuzub. All rights reserved. Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). Distribution and reuse, in part or in any form, is strictly frowned upon; usage and permissions: 1@like.audio
//! The CARTS rack (the XTM's TONES ▸ CARTS; user, 2026-12-06: "a module called PL400 … 4 buttons with a red selector
//! box for playing files. playing the button starts it … then stops it. there is a loop button beside it. and it
//! blinks when 10% left", "clicking the screw at the top changes the audio tracks it is playing back", "a rack under
//! tones that plays these carts", "a library module manager … handles the save and the playlists").
//!
//! The LIBRARY is a folder of audio files (`~/Music/Carts`, or WBS_CARTS_DIR), read on start and on RESCAN. A
//! PLAYLIST is an ordered list of library tracks, laid across the rack's carts in order: PL400 #1 plays tracks 1-4,
//! #2 tracks 5-8 … Each PL400 has an offset into the playlist; its top screw moves it on four tracks (round to the
//! start after the last). Picking a track on a cart's red screen writes it into the playlist at that cart's place.
//! The playlists, their offsets and LOOP keys are kept in carts.json by SAVE (dirty until then).
//!
//! Each PL400 is one stereo 48 kHz MXL flow `wbs-carts-pl400-<n>` (its four carts summed), with its own AES67
//! transmitter (aes67 on_demand). A cart plays from the top when its key is pressed and stops when pressed again; at
//! its end it stops, or starts again while its LOOP is latched. Files are decoded whole into memory (decode.rs) when
//! a cart takes them, off the writing loop.
//!
//! GET  /api/carts  {dir, library: [{path, name, secs}], playlists: [name], current, dirty, tracks: [path],
//!                   modules: [{flow, offset, carts: [{track, name, secs, pos_s, playing, loop, ready, error}]}], error}
//! POST /api/carts  {"play": [m, c]} (start / stop)   {"loop": [m, c]}   {"screw": m}   {"assign": [m, c], "track": p}
//!                  {"select": name}  {"save": true}  {"save_as": name}  {"delete": name}  {"rescan": true}
//!                  {"add": path}  {"remove": i}  {"move": [i, -1 | 1]}

mod decode;
mod plugin;
pub use plugin::plug;

use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Duration;
use wbs_mxl::{current_tai_ns, engine, MxlFlow};

pub const SAMPLE_RATE: u32 = 48_000;
const SR: u64 = SAMPLE_RATE as u64;
const MAX_BLOCK: u64 = SR / 10;
const RING_S: usize = 2;
/// PL400s in the rack, carts on each.
pub const MODS: usize = 8;
pub const CARTS: usize = 4;

pub fn flow_id(m: usize) -> String {
    format!("wbs-carts-pl400-{}", m + 1)
}

#[derive(Clone, Default)]
struct Playlist {
    tracks: Vec<String>,
    offsets: [usize; MODS],
    loops: [[bool; CARTS]; MODS],
}

impl Playlist {
    fn laid(tracks: Vec<String>) -> Playlist {
        Playlist { tracks, offsets: std::array::from_fn(|m| m * CARTS), loops: Default::default() }
    }
    fn track(&self, m: usize, c: usize) -> &str {
        self.tracks.get(self.offsets[m] + c).map(String::as_str).unwrap_or("")
    }
}

#[derive(Default)]
struct Cart {
    track: String,
    pcm: Option<Arc<Vec<f32>>>,
    /// frame
    pos: usize,
    playing: bool,
    error: String,
}

struct LibItem {
    path: String,
    name: String,
    secs: f64,
}

struct State {
    dir: PathBuf,
    library: Vec<LibItem>,
    playlists: BTreeMap<String, Playlist>,
    current: String,
    dirty: bool,
    carts: [[Cart; CARTS]; MODS],
    error: String,
}

impl State {
    fn pl(&self) -> &Playlist {
        &self.playlists[&self.current]
    }
    fn pl_mut(&mut self) -> &mut Playlist {
        self.dirty = true;
        self.playlists.get_mut(&self.current).expect("current playlist")
    }
}

fn state() -> MutexGuard<'static, State> {
    static S: OnceLock<Mutex<State>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(load())).lock().unwrap_or_else(|e| e.into_inner())
}

/// Decoded files, by library path (only those a cart holds are kept).
fn cache() -> MutexGuard<'static, HashMap<String, Arc<Vec<f32>>>> {
    static C: OnceLock<Mutex<HashMap<String, Arc<Vec<f32>>>>> = OnceLock::new();
    C.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

fn decoding() -> MutexGuard<'static, HashSet<String>> {
    static D: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    D.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

/// The library folder: WBS_CARTS_DIR, else ~/Music/Carts.
pub fn library_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("WBS_CARTS_DIR") {
        return PathBuf::from(d);
    }
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    home.join("Music").join("Carts")
}

fn save_path() -> PathBuf {
    wbs_log::log_path().with_file_name("carts.json")
}

fn scan(dir: &Path) -> Vec<LibItem> {
    fn walk(root: &Path, d: &Path, out: &mut Vec<LibItem>) {
        let Ok(rd) = std::fs::read_dir(d) else { return };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(root, &p, out);
            } else if p.extension().and_then(|x| x.to_str()).is_some_and(|x| decode::EXTS.contains(&x.to_ascii_lowercase().as_str())) {
                let rel = p.strip_prefix(root).unwrap_or(&p).components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/");
                let name = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                out.push(LibItem { secs: decode::seconds(&p), path: rel, name });
            }
        }
    }
    let _ = std::fs::create_dir_all(dir);
    let mut out = Vec::new();
    walk(dir, dir, &mut out);
    out.sort_by(|a, b| a.path.to_lowercase().cmp(&b.path.to_lowercase()));
    out
}

fn load() -> State {
    let dir = library_dir();
    let library = scan(&dir);
    let v = std::fs::read_to_string(save_path()).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).unwrap_or(Value::Null);
    let mut playlists = BTreeMap::new();
    if let Some(m) = v.get("playlists").and_then(Value::as_object) {
        for (name, p) in m {
            let tracks = p.get("tracks").and_then(Value::as_array).map(|a| a.iter().map(|x| x.as_str().unwrap_or("").to_string()).collect()).unwrap_or_default();
            let mut pl = Playlist::laid(tracks);
            if let Some(o) = p.get("offsets").and_then(Value::as_array) {
                for (m, x) in o.iter().enumerate().take(MODS) {
                    pl.offsets[m] = x.as_u64().unwrap_or(0) as usize;
                }
            }
            if let Some(l) = p.get("loops").and_then(Value::as_array) {
                for (m, row) in l.iter().enumerate().take(MODS) {
                    for (c, x) in row.as_array().into_iter().flatten().enumerate().take(CARTS) {
                        pl.loops[m][c] = x.as_bool().unwrap_or(false);
                    }
                }
            }
            playlists.insert(name.clone(), pl);
        }
    }
    if playlists.is_empty() {
        // the first playlist: the whole library, in order
        playlists.insert("CARTS 1".into(), Playlist::laid(library.iter().map(|i| i.path.clone()).collect()));
    }
    let current = v.get("current").and_then(Value::as_str).filter(|c| playlists.contains_key(*c)).map(String::from).unwrap_or_else(|| playlists.keys().next().cloned().unwrap_or_default());
    State { dir, library, playlists, current, dirty: false, carts: Default::default(), error: String::new() }
}

fn save(s: &mut State) -> Result<(), String> {
    let pls: Map<String, Value> = s
        .playlists
        .iter()
        .map(|(n, p)| (n.clone(), json!({"tracks": p.tracks, "offsets": p.offsets, "loops": p.loops})))
        .collect();
    let path = save_path();
    if let Some(d) = path.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    std::fs::write(&path, json!({"current": s.current, "playlists": pls}).to_string()).map_err(|e| format!("{}: {e}", path.display()))?;
    s.dirty = false;
    wbs_log::info("carts", &format!("playlists saved ({})", path.display()));
    Ok(())
}

/// Every cart takes the track its place in the playlist holds: a changed one stops and loads (decoded off the lock).
fn lay(s: &mut State) {
    let mut want: Vec<String> = Vec::new();
    for m in 0..MODS {
        for c in 0..CARTS {
            let t = s.pl().track(m, c).to_string();
            let cart = &mut s.carts[m][c];
            if cart.track != t {
                *cart = Cart { track: t.clone(), ..Default::default() };
            }
            if !t.is_empty() {
                if cart.pcm.is_none() {
                    cart.pcm = cache().get(&t).cloned();
                }
                want.push(t);
            }
        }
    }
    cache().retain(|k, _| want.contains(k));
    for t in want {
        if cache().contains_key(&t) || !decoding().insert(t.clone()) {
            continue;
        }
        let full = s.dir.join(&t);
        std::thread::Builder::new()
            .name("carts-decode".into())
            .spawn(move || {
                let r = decode::decode(&full, SAMPLE_RATE);
                decoding().remove(&t);
                let mut s = state();
                match r {
                    Ok(pcm) => {
                        let pcm = Arc::new(pcm);
                        cache().insert(t.clone(), pcm.clone());
                        s.carts.iter_mut().flatten().filter(|c| c.track == t).for_each(|c| c.pcm = Some(pcm.clone()));
                    }
                    Err(e) => {
                        wbs_log::warn("carts", &e);
                        s.carts.iter_mut().flatten().filter(|c| c.track == t).for_each(|c| c.error = e.clone());
                    }
                }
            })
            .ok();
    }
}

static STARTED: AtomicBool = AtomicBool::new(false);

pub fn start() {
    if STARTED.swap(true, Ordering::AcqRel) {
        return;
    }
    lay(&mut state());
    std::thread::Builder::new().name("carts".into()).spawn(write_loop).ok();
}

fn now_sample() -> u64 {
    (current_tai_ns() as u128 * SR as u128 / 1_000_000_000) as u64
}

fn write_loop() {
    let e = engine();
    let flows: Vec<Arc<MxlFlow>> = (0..MODS)
        .map(|m| {
            let f = Arc::new(MxlFlow::new(&e.shm_base_dir(), &e.domain_id(), &flow_id(m), &format!("PL400 {}", m + 1), SAMPLE_RATE, 2, SR as usize * RING_S, 256, "generator"));
            f.ensure_open();
            wbs_mxl::register_flow(f.clone());
            f
        })
        .collect();
    wbs_log::info("carts", &format!("{MODS} PL400 cart players ready (library {})", library_dir().display()));
    let mut cursor = now_sample().saturating_sub(SR / 100);
    loop {
        let now = now_sample();
        if now <= cursor || now - cursor > MAX_BLOCK * 4 {
            if now.abs_diff(cursor) > MAX_BLOCK * 4 {
                cursor = now.saturating_sub(SR / 100);
            }
            std::thread::sleep(Duration::from_millis(2));
            continue;
        }
        let n = (now - cursor).min(MAX_BLOCK) as usize;
        let mut outs: Vec<[Vec<f64>; 2]> = (0..MODS).map(|_| [vec![0.0; n], vec![0.0; n]]).collect();
        {
            let mut s = state();
            let loops = s.pl().loops;
            for (m, out) in outs.iter_mut().enumerate() {
                for c in 0..CARTS {
                    let lp = loops[m][c];
                    let cart = &mut s.carts[m][c];
                    if !cart.playing {
                        continue;
                    }
                    let Some(pcm) = cart.pcm.clone() else { continue };
                    let frames = pcm.len() / 2;
                    if frames == 0 {
                        cart.playing = false;
                        continue;
                    }
                    for k in 0..n {
                        if cart.pos >= frames {
                            if lp {
                                cart.pos = 0;
                            } else {
                                cart.playing = false;
                                cart.pos = 0;
                                break;
                            }
                        }
                        out[0][k] += pcm[cart.pos * 2] as f64;
                        out[1][k] += pcm[cart.pos * 2 + 1] as f64;
                        cart.pos += 1;
                    }
                }
            }
        }
        for (f, out) in flows.iter().zip(outs) {
            wbs_mxl::write_planar_at(f, cursor, &out);
        }
        cursor += n as u64;
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// GET /api/carts
pub fn status() -> Value {
    let s = state();
    let pl = s.pl();
    let name_of = |p: &str| s.library.iter().find(|i| i.path == p).map(|i| i.name.clone()).unwrap_or_else(|| Path::new(p).file_stem().map(|x| x.to_string_lossy().into_owned()).unwrap_or_default());
    let secs_of = |p: &str| s.library.iter().find(|i| i.path == p).map(|i| i.secs).unwrap_or(0.0);
    let modules: Vec<Value> = (0..MODS)
        .map(|m| {
            let carts: Vec<Value> = (0..CARTS)
                .map(|c| {
                    let k = &s.carts[m][c];
                    let secs = k.pcm.as_ref().map(|p| p.len() as f64 / 2.0 / SR as f64).unwrap_or_else(|| secs_of(&k.track));
                    json!({
                        "track": k.track, "name": if k.track.is_empty() { String::new() } else { name_of(&k.track) },
                        "secs": secs, "pos_s": k.pos as f64 / SR as f64, "playing": k.playing, "loop": pl.loops[m][c],
                        "ready": k.pcm.is_some(), "error": k.error,
                    })
                })
                .collect();
            json!({"flow": flow_id(m), "offset": pl.offsets[m], "carts": carts})
        })
        .collect();
    json!({
        "running": STARTED.load(Ordering::Acquire),
        "dir": s.dir.to_string_lossy(),
        "library": s.library.iter().map(|i| json!({"path": i.path, "name": i.name, "secs": i.secs})).collect::<Vec<_>>(),
        "playlists": s.playlists.keys().collect::<Vec<_>>(),
        "current": s.current,
        "dirty": s.dirty,
        "tracks": pl.tracks,
        "modules": modules,
        "error": s.error,
    })
}

fn mc(v: &Value) -> Result<(usize, usize), String> {
    let a = v.as_array().filter(|a| a.len() == 2).ok_or("[module, cart]")?;
    let m = a[0].as_u64().ok_or("module")? as usize;
    let c = a[1].as_u64().ok_or("cart")? as usize;
    if m >= MODS || c >= CARTS {
        return Err(format!("no cart [{m}, {c}]: modules 0-{}, carts 0-{}", MODS - 1, CARTS - 1));
    }
    Ok((m, c))
}

fn clean_name(v: &Value) -> Result<String, String> {
    let n = v.as_str().ok_or("a name")?.trim().to_uppercase();
    if n.is_empty() {
        return Err("a name".into());
    }
    Ok(n.chars().take(16).collect())
}

/// POST /api/carts
pub fn post(d: &Map<String, Value>) -> Result<Value, String> {
    {
        let mut s = state();
        if let Some(v) = d.get("play") {
            let (m, c) = mc(v)?;
            let k = &mut s.carts[m][c];
            if k.track.is_empty() {
                return Err("an empty cart: pick a track on its screen".into());
            }
            // pressed: from the top; pressed again: stop
            k.playing = !k.playing;
            k.pos = 0;
        }
        if let Some(v) = d.get("loop") {
            let (m, c) = mc(v)?;
            let l = &mut s.pl_mut().loops[m][c];
            *l = !*l;
        }
        if let Some(v) = d.get("screw") {
            let m = v.as_u64().ok_or("screw: a module")? as usize;
            if m >= MODS {
                return Err(format!("no PL400 {m}"));
            }
            let len = s.pl().tracks.len();
            let p = s.pl_mut();
            p.offsets[m] += CARTS;
            if p.offsets[m] >= len {
                p.offsets[m] = 0;
            }
            lay(&mut s);
        }
        if let Some(v) = d.get("assign") {
            let (m, c) = mc(v)?;
            let t = d.get("track").and_then(Value::as_str).ok_or("track: a library path (\"\" empties the cart)")?.to_string();
            if !t.is_empty() && !s.library.iter().any(|i| i.path == t) {
                return Err(format!("{t} is not in the library"));
            }
            let p = s.pl_mut();
            let i = p.offsets[m] + c;
            if p.tracks.len() <= i {
                p.tracks.resize(i + 1, String::new());
            }
            p.tracks[i] = t;
            while p.tracks.last().is_some_and(String::is_empty) {
                p.tracks.pop();
            }
            lay(&mut s);
        }
        if let Some(v) = d.get("add") {
            let t = v.as_str().ok_or("add: a library path")?.to_string();
            if !s.library.iter().any(|i| i.path == t) {
                return Err(format!("{t} is not in the library"));
            }
            s.pl_mut().tracks.push(t);
            lay(&mut s);
        }
        if let Some(v) = d.get("remove") {
            let i = v.as_u64().ok_or("remove: a place in the playlist")? as usize;
            if i >= s.pl().tracks.len() {
                return Err(format!("the playlist has no track {}", i + 1));
            }
            s.pl_mut().tracks.remove(i);
            lay(&mut s);
        }
        if let Some(v) = d.get("move") {
            let a = v.as_array().filter(|a| a.len() == 2).ok_or("move: [place, -1 | 1]")?;
            let i = a[0].as_u64().ok_or("move: place")? as usize;
            let j = i as i64 + a[1].as_i64().ok_or("move: -1 | 1")?.signum();
            let len = s.pl().tracks.len();
            if i < len && j >= 0 && (j as usize) < len {
                s.pl_mut().tracks.swap(i, j as usize);
                lay(&mut s);
            }
        }
        if let Some(v) = d.get("select") {
            let n = v.as_str().ok_or("select: a playlist")?;
            if !s.playlists.contains_key(n) {
                return Err(format!("no playlist {n}"));
            }
            s.current = n.to_string();
            s.carts.iter_mut().flatten().for_each(|c| c.playing = false);
            lay(&mut s);
            save(&mut s)?; // the pick is remembered; the playlists' own edits wait for SAVE
        }
        if let Some(v) = d.get("save_as") {
            let n = clean_name(v)?;
            let p = s.pl().clone();
            s.playlists.insert(n.clone(), p);
            s.current = n;
            save(&mut s)?;
        }
        if let Some(v) = d.get("delete") {
            let n = v.as_str().ok_or("delete: a playlist")?.to_string();
            if s.playlists.len() < 2 {
                return Err("the last playlist stays".into());
            }
            if s.playlists.remove(&n).is_none() {
                return Err(format!("no playlist {n}"));
            }
            if s.current == n {
                s.current = s.playlists.keys().next().cloned().unwrap_or_default();
                s.carts.iter_mut().flatten().for_each(|c| c.playing = false);
                lay(&mut s);
            }
            save(&mut s)?;
        }
        if d.get("save").and_then(Value::as_bool) == Some(true) {
            save(&mut s)?;
        }
        if d.get("rescan").and_then(Value::as_bool) == Some(true) {
            let dir = s.dir.clone();
            drop(s);
            let lib = scan(&dir); // off the lock: it opens every file
            let mut s = state();
            s.library = lib;
            lay(&mut s);
        }
    }
    Ok(status())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playlist_laid_four_a_module() {
        let p = Playlist::laid((1..=10).map(|i| format!("t{i}.wav")).collect());
        assert_eq!(p.track(0, 0), "t1.wav");
        assert_eq!(p.track(1, 3), "t8.wav");
        assert_eq!(p.track(2, 1), "t10.wav");
        assert_eq!(p.track(2, 2), "");
        assert_eq!(flow_id(7), "wbs-carts-pl400-8");
    }
}
