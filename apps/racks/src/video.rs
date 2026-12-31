// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The picture of an M423 Long Delay (XTM.WBSps.ca#282, profanity delay): an MXL (Media eXchange Layer) video flow held
//! back as long as the module's sound is, dumped with it and covered while it rebuilds.
//!
//! One state machine owns both: the M423's DSP (Digital Signal Processing). This file only tells a picture delay
//! (utils/video-delay, a child process) what the sound does now, and compares the delay the picture reports with the
//! sound's: more than one picture apart raises an alarm.
//!
//! API (Application Programming Interface):
//! - POST /api/racks {"id": "M423", "video": {"source": "<flow id>"|"", "cover": ""|"black"|"<flow id>"}}
//! - GET  /api/racks/video: the video flows that can be a source or a cover
//! - GET  /api/racks: `racks.M423.meters.video` says what both delays are, and the alarm
//!
//! Why a separate file: the picture is one job, apart from the audio thread (worker.rs).

use crate::{all_modules, lock};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex, Once};
use std::time::{Duration, Instant, SystemTime};
use wbs_video_delay::{Job, Order, Report, FLAG};

/// How often the sound is looked at: a DUMP reaches the picture within this.
const LOOK: Duration = Duration::from_millis(5);
/// Sound with no new block for this long has stopped; the picture is then held back.
const SOUND_STOOD: Duration = Duration::from_millis(500);
/// A difference that lasts this long is an alarm: a changed delay is on its way for less.
const HOLD: Duration = Duration::from_millis(300);
/// A report older than this is no report.
const REPORT_OLD: Duration = Duration::from_secs(1);
/// A picture process that stopped by itself starts again after this long.
const AGAIN: Duration = Duration::from_secs(3);

/// What the user chose.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Setting {
    /// The video flow to delay ("": no picture).
    pub source: String,
    /// While a DUMP rebuilds: "" the delayed programme, "black", or a video flow.
    pub cover: String,
}

/// Gives the output flow of the picture of module `id`. Why: a fixed identifier, so a receiver stays connected.
///
/// A module of a console (`M423.2@Pauline`) is its own module, so its picture has its own flow: the console's name is
/// in the third and fourth groups, which are `4000-8000` for a module of the ordinary racks.
pub(crate) fn output_flow(id: &str) -> String {
    let (module, console) = id.split_once('@').unwrap_or((id, ""));
    let copy_number = module.split_once('.').and_then(|(_, copy_text)| copy_text.parse::<u32>().ok()).unwrap_or(1);
    let console_mark = if console.is_empty() { 0 } else { console_number(console) };
    format!("57425343-4c44-4{:03x}-8{:03x}-{copy_number:012}", console_mark >> 12, console_mark & 0xfff)
}

/// Gives a number of 1 … 16 777 215 for a console's name, the same in each run and each version of the Tap (the
/// FNV-1a (Fowler-Noll-Vo) sum of the name). Why not the hasher of the standard library: its result may change.
fn console_number(console: &str) -> u32 {
    let sum = console.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |sum, byte| (sum ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3));
    (sum % 0x00ff_ffff) as u32 + 1
}

/// Takes the "video" field of a POST. Errors: why it cannot.
pub(crate) fn take(id: &str, setting: &mut Setting, requested: &Value) -> Result<(), String> {
    if crate::model_of(id) != "M423" {
        return Err(format!("{id} has no picture delay (the M423 Long Delay has)"));
    }
    let object = requested.as_object().ok_or("video must be {source, cover}")?;
    let mut new = setting.clone();
    for (name, value) in object {
        let flow = value.as_str().ok_or_else(|| format!("video {name} must be text"))?.trim().to_string();
        if flow == output_flow(id) {
            return Err(format!("{id} cannot take its own picture"));
        }
        // the identifier becomes a folder name
        if flow.contains(['/', '\\']) || flow.contains("..") {
            return Err(format!("video {name}: not a flow"));
        }
        match name.as_str() {
            "source" => new.source = flow,
            "cover" => new.cover = flow,
            _ => return Err(format!("video has no '{name}'")),
        }
    }
    *setting = new;
    Ok(())
}

/// Gives the folders of the video flows below `folder`, at most 4 deep: (flow id, label, the flow's own folder).
fn video_flows_below(folder: &Path, depth: usize, found: &mut Vec<(String, String, PathBuf)>) {
    for path in std::fs::read_dir(folder).into_iter().flatten().flatten().map(|entry| entry.path()).filter(|path| path.is_dir()) {
        if path.extension().is_none_or(|extension| extension != "mxl-flow") {
            if depth < 4 {
                video_flows_below(&path, depth + 1, found);
            }
            continue;
        }
        let Some(definition) = std::fs::read(path.join("flow_def.json")).ok().and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok()) else { continue };
        if definition["format"] != "urn:x-nmos:format:video" || definition["media_type"] != "video/v210" {
            continue;
        }
        let id = path.file_stem().and_then(|name| name.to_str()).unwrap_or_default().to_string();
        let label = definition["label"].as_str().unwrap_or(&id).to_string();
        found.push((id, label, path));
    }
}

/// Every v210 video flow on this machine, by label.
fn video_flows() -> Vec<(String, String, PathBuf)> {
    let mut found = Vec::new();
    video_flows_below(Path::new(&wbs_common::shared_memory_base()), 0, &mut found);
    found.sort();
    found.sort_by(|first, second| first.1.cmp(&second.1));
    found
}

/// Gives GET /api/racks/video.
pub(crate) fn sources() -> Value {
    json!({"sources": video_flows().into_iter().map(|(id, label, _)| json!({"id": id, "label": label})).collect::<Vec<_>>()})
}

/// What the module says about its sound now.
struct Sound {
    /// A source flow is chosen.
    chosen: bool,
    /// The rack's IN.
    on: bool,
    meters: Value,
}

/// The count of the sound's blocks and when it last moved.
struct Blocks {
    count: u64,
    moved: Instant,
}

/// Gives the order to the picture for what the sound does now.
fn order_of(sound: &Sound, cover: &str, blocks: &mut Blocks, now: Instant) -> Order {
    let count = sound.meters["blocks"].as_u64().unwrap_or(0);
    if count != blocks.count {
        *blocks = Blocks { count, moved: now };
    }
    let running = count > 0 && now.duration_since(blocks.moved) < SOUND_STOOD;
    let delay_seconds = match (sound.chosen, sound.on) {
        (false, _) => None,
        // the module is OUT: the sound passes with no delay
        (true, false) => Some(0.0),
        (true, true) => sound.meters["programme_seconds"].as_f64().filter(|_| running),
    };
    Order {
        delay_seconds,
        keep_seconds: sound.meters["held_seconds"].as_f64().unwrap_or(0.0),
        dumps: sound.meters["dumps"].as_u64().unwrap_or(0),
        covering: sound.on && sound.meters["covering"].as_bool().unwrap_or(false),
        cover: cover.to_string(),
    }
}

/// What is wrong now, if anything: the two delays more than a picture apart, or no picture.
fn wrong(order: &Order, report: &Report, report_age: Duration) -> Option<String> {
    if report_age >= REPORT_OLD {
        return Some("NO PICTURE OUTPUT".into());
    }
    if !report.fault.is_empty() {
        return Some(report.fault.clone());
    }
    let Some(sound) = order.delay_seconds else { return Some("NO SOUND: THE PICTURE IS HELD BACK".into()) };
    // the cover is what was asked for
    if order.covering && !order.cover.is_empty() {
        return None;
    }
    match report.shown_seconds {
        None if sound > report.most_seconds => Some(format!("THE PICTURE MEMORY HOLDS ONLY {:.1} s OF {sound:.1} s", report.most_seconds)),
        None => Some("THE PICTURE IS NOT HELD YET".into()),
        Some(picture) => ((picture - sound).abs() > report.picture_seconds + 1e-6).then(|| format!("PICTURE {picture:.2} s, SOUND {sound:.2} s")),
    }
}

/// An alarm that is raised after `HOLD` and cleared at once.
#[derive(Default)]
struct Alarm {
    since: Option<Instant>,
    text: String,
}

impl Alarm {
    /// Takes what is wrong now; gives true when the alarm was raised or cleared.
    fn take(&mut self, wrong: Option<String>, now: Instant) -> bool {
        let before = !self.text.is_empty();
        match wrong {
            None => {
                self.since = None;
                self.text.clear();
            }
            Some(text) => {
                if now.duration_since(*self.since.get_or_insert(now)) >= HOLD {
                    self.text = text;
                }
            }
        }
        before == self.text.is_empty()
    }
}

/// The picture process of one module.
struct Picture {
    child: Child,
    orders: ChildStdin,
    report: Arc<Mutex<(Report, Instant)>>,
    job: Job,
    /// When the source's flow was made: a writer that started again is a new flow under the old identifier.
    source_made: Option<SystemTime>,
    sent: Option<Order>,
}

impl Picture {
    /// Ends the process: the end of its orders first, so that it releases its flow.
    fn stop(self) {
        let Picture { mut child, orders, job, .. } = self;
        drop(orders);
        let asked = Instant::now();
        while asked.elapsed() < Duration::from_secs(1) && matches!(child.try_wait(), Ok(None)) {
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = child.kill();
        let _ = child.wait();
        let _ = std::fs::remove_dir_all(Path::new(&job.domain).join(format!("{}.mxl-flow", job.output_flow)));
    }
}

/// The picture of one module: its process, the sound's blocks and the alarm.
struct Follower {
    picture: Option<Picture>,
    blocks: Blocks,
    alarm: Alarm,
    fault: String,
    started: Option<Instant>,
}

/// The program of the picture delay: `WBS_VIDEO_DELAY_PROGRAM`, else this one.
fn program() -> Option<PathBuf> {
    std::env::var_os("WBS_VIDEO_DELAY_PROGRAM").map(PathBuf::from).or_else(|| std::env::current_exe().ok())
}

/// The folders that may hold libmxl, for the child: that of WBS_MXL_SO, the Tap's own, /opt/mxl.
fn library_path() -> String {
    let mut folders: Vec<PathBuf> = Vec::new();
    folders.extend(std::env::var("WBS_MXL_SO").ok().and_then(|path| Path::new(&path).parent().map(Path::to_path_buf)));
    if let Some(folder) = std::env::current_exe().ok().and_then(|executable| executable.parent().map(Path::to_path_buf)) {
        folders.push(folder.join("lib"));
        folders.push(folder);
    }
    folders.push("/opt/mxl/lib".into());
    folders.retain(|folder| folder.is_dir());
    let mut text: Vec<String> = folders.iter().map(|folder| folder.display().to_string()).collect();
    text.extend(std::env::var("LD_LIBRARY_PATH").ok().filter(|path| !path.is_empty()));
    text.join(":")
}

/// Gives when a flow was made (the time of its definition file).
fn made(folder: &Path) -> Option<SystemTime> {
    std::fs::metadata(folder.join("flow_def.json")).and_then(|metadata| metadata.modified()).ok()
}

/// Starts the picture process of module `id` for the source in `folder`.
fn start_picture(id: &str, source: &str, label: &str, folder: &Path) -> Result<Picture, String> {
    let domain = folder.parent().ok_or("the source has no domain")?;
    let job = Job { domain: domain.display().to_string(), input_flow: source.into(), output_flow: output_flow(id), label: format!("{label} DELAYED") };
    // a flow left by an earlier run keeps its old raster: this identifier is this module's own
    let _ = std::fs::remove_dir_all(domain.join(format!("{}.mxl-flow", job.output_flow)));
    let program = program().ok_or("no program")?;
    let log = std::fs::File::create(wbs_log::log_path().with_file_name(format!("video-delay-{id}.log"))).map(Stdio::from).unwrap_or_else(|_| Stdio::null());
    let mut command = Command::new(program);
    command.arg(FLAG).arg(serde_json::to_string(&job).map_err(|error| error.to_string())?).env("LD_LIBRARY_PATH", library_path()).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(log);
    wbs_sys::die_with_parent(&mut command);
    let mut child = command.spawn().map_err(|error| format!("THE PICTURE DELAY DID NOT START: {error}"))?;
    let orders = child.stdin.take().ok_or("no standard input")?;
    let said = child.stdout.take().ok_or("no standard output")?;
    let report = Arc::new(Mutex::new((Report::default(), Instant::now())));
    let kept = report.clone();
    std::thread::spawn(move || {
        for line in std::io::BufReader::new(said).lines().map_while(Result::ok) {
            if let Ok(next) = serde_json::from_str::<Report>(&line) {
                *lock(&kept) = (next, Instant::now());
            }
        }
    });
    wbs_log::information("racks", &format!("{id}: delaying the picture {source}"));
    Ok(Picture { child, orders, report, job, source_made: made(folder), sent: None })
}

impl Follower {
    fn new() -> Follower {
        Follower { picture: None, blocks: Blocks { count: 0, moved: Instant::now() }, alarm: Alarm::default(), fault: String::new(), started: None }
    }

    /// Ends the picture process.
    fn stop(&mut self) {
        if let Some(picture) = self.picture.take() {
            picture.stop();
        }
    }

    /// Looks at the process and the source: starts, restarts or stops the process. Why: not at every look (it reads files).
    fn watch(&mut self, id: &str, setting: &Setting) {
        let found = video_flows().into_iter().find(|(flow, _, _)| *flow == setting.source);
        if let Some(picture) = self.picture.as_mut() {
            if let Ok(Some(status)) = picture.child.try_wait() {
                self.fault = format!("THE PICTURE DELAY STOPPED ({status})");
                wbs_log::warn("racks", &format!("{id}: {}", self.fault));
                self.stop();
                return;
            }
        }
        let changed = self.picture.as_ref().is_some_and(|picture| picture.job.input_flow != setting.source || found.as_ref().is_some_and(|(_, _, folder)| made(folder) != picture.source_made));
        if changed {
            self.stop();
            self.started = None;
        }
        if self.picture.is_some() || self.started.is_some_and(|at| at.elapsed() < AGAIN) {
            return;
        }
        let Some((_, label, folder)) = found else {
            self.fault = "NO PICTURE SOURCE".into();
            return;
        };
        self.started = Some(Instant::now());
        match start_picture(id, &setting.source, &label, &folder) {
            Ok(picture) => {
                self.picture = Some(picture);
                self.fault.clear();
            }
            Err(error) => self.fault = error,
        }
    }

    /// Tells the picture what the sound does and judges its answer; gives what GET /api/racks says.
    fn tell(&mut self, id: &str, setting: &Setting, sound: &Sound) -> Value {
        let now = Instant::now();
        let order = order_of(sound, &setting.cover, &mut self.blocks, now);
        let mut report = Report::default();
        let mut problem = Some(self.fault.clone()).filter(|fault| !fault.is_empty());
        if let Some(picture) = self.picture.as_mut() {
            if picture.sent.as_ref() != Some(&order) {
                let text = serde_json::to_string(&order).unwrap_or_default();
                if writeln!(picture.orders, "{text}").and_then(|()| picture.orders.flush()).is_ok() {
                    picture.sent = Some(order.clone());
                }
            }
            let (said, at) = lock(&picture.report).clone();
            problem = wrong(&order, &said, now.duration_since(at));
            report = said;
        }
        if self.alarm.take(problem, now) {
            match self.alarm.text.as_str() {
                "" => wbs_log::information("racks", &format!("{id}: picture and sound agree again")),
                text => wbs_log::warn("racks", &format!("{id}: ALARM {text}")),
            }
        }
        json!({
            "source": setting.source, "cover": setting.cover, "output_flow": self.picture.as_ref().map(|picture| picture.job.output_flow.clone()),
            "sound_seconds": order.delay_seconds, "picture_seconds": report.shown_seconds, "picture": report.picture,
            "most_seconds": report.most_seconds, "alarm": self.alarm.text,
        })
    }
}

/// Starts the thread that follows the sound of every module with a picture. A second call does nothing.
pub(crate) fn start() {
    static STARTED: Once = Once::new();
    STARTED.call_once(|| {
        std::thread::Builder::new().name("racks-video".into()).spawn(follow).ok();
    });
}

/// Follows the sound of every module with a picture, for as long as the Tap runs (the children die with this thread).
fn follow() {
    let mut followers: BTreeMap<String, Follower> = BTreeMap::new();
    let mut watched = Instant::now() - Duration::from_secs(1);
    loop {
        let modules = all_modules();
        let watch = watched.elapsed() >= Duration::from_millis(500);
        if watch {
            watched = Instant::now();
        }
        for (id, module) in modules {
            let (setting, sound) = {
                let locked = lock(&module);
                if locked.video.source.is_empty() {
                    drop(locked);
                    if let Some(mut follower) = followers.remove(&id) {
                        follower.stop();
                        lock(&module).video_status = None;
                    }
                    continue;
                }
                (locked.video.clone(), Sound { chosen: !locked.source.is_empty(), on: locked.insert.on, meters: locked.insert.dsp.meters() })
            };
            let follower = followers.entry(id.clone()).or_insert_with(Follower::new);
            if watch {
                follower.watch(&id, &setting);
            }
            let status = follower.tell(&id, &setting, &sound);
            lock(&module).video_status = Some(status);
        }
        std::thread::sleep(LOOK);
    }
}

#[cfg(test)]
#[path = "video_tests.rs"]
mod tests;
