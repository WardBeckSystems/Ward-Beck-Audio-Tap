// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! What the video functions of CONDITIONING share: the MXL (Media eXchange Layer) video flows on this machine, the child
//! program that changes one of them into another, and the latency that child adds. The child is a `gst-launch-1.0`
//! pipeline (scaler.rs) or the Tap's own converter (dynamic.rs).
//!
//! Why a separate file: scaler.rs (XTM.WBSps.ca#272) says what a pipeline does; starting, watching and stopping it is
//! one job for every such function. Nothing links to GStreamer.
//!
//! The latency is read from the two flows themselves. A pipeline keeps the grain index of its input, so it is the time
//! between the two writes of the same grain.

use crate::crop::Raster;
use serde::{de::DeserializeOwned, Serialize};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// A changed pipeline waits this long before it starts, so that a turning knob does not restart it at every step.
const SETTLE: Duration = Duration::from_millis(700);
/// A pipeline that stopped by itself starts again after this long.
const AGAIN: Duration = Duration::from_secs(3);
/// The number of latency readings the middle one is taken from.
const READINGS: usize = 9;
/// The number of latency readings averaged when the rate is changed.
const CONVERTED_READINGS: usize = 20;
/// Where the head index and the last write time (nanoseconds) are in an MXL flow's `data` file.
const HEAD_INDEX_AT: usize = 200;
const WRITE_TIME_AT: usize = 208;

/// Tells if a character has no other meaning in a `gst-launch-1.0` line than itself.
///
/// Why: that program joins its arguments again and reads them as one text. A quotation mark ends a value there, so what
/// follows it would be read as the next parts of the pipeline.
fn is_plain_character(character: char) -> bool {
    !matches!(character, '"' | '\\') && !character.is_control()
}

/// Tells if a folder name can go into a `gst-launch-1.0` line. Why: a flow with another one is not listed; a changed name
/// would be another folder.
fn is_plain(name: &str) -> bool {
    name.chars().all(is_plain_character)
}

/// Gives a label without the characters that a `gst-launch-1.0` line gives another meaning.
fn plain_text(label: &str) -> String {
    label.chars().filter(|character| is_plain_character(*character)).collect()
}

/// One video flow on this machine.
#[derive(Clone, Debug, PartialEq)]
pub struct Flow {
    pub flow_id: String,
    pub label: String,
    pub domain: PathBuf,
    pub media_type: String,
    pub raster: Raster,
    pub progressive: bool,
    /// Grains per second, as a fraction: pictures of a progressive flow, fields of an interlaced one.
    pub rate_numerator: u64,
    pub rate_denominator: u64,
    /// SDR (Standard Dynamic Range), PQ (Perceptual Quantizer) or HLG (Hybrid Log-Gamma).
    pub transfer_characteristic: String,
}

impl Flow {
    /// Reads a flow folder. None for a flow that is not video.
    pub fn read(folder: &Path) -> Option<Flow> {
        let definition: Value = serde_json::from_str(&std::fs::read_to_string(folder.join("flow_def.json")).ok()?).ok()?;
        if definition["format"] != "urn:x-nmos:format:video" || definition["unborn"] == true {
            return None;
        }
        let flow_id = folder.file_name()?.to_str()?.strip_suffix(".mxl-flow")?.to_string();
        if !is_plain(folder.to_str()?) {
            return None;
        }
        let number = |pointer: &str| -> Option<u64> { definition.pointer(pointer)?.as_u64() };
        let progressive = definition["interlace_mode"].as_str().is_none_or(|mode| mode == "progressive");
        Some(Flow {
            label: plain_text(definition["label"].as_str().unwrap_or(&flow_id)),
            domain: folder.parent()?.to_path_buf(),
            media_type: definition["media_type"].as_str().unwrap_or("").to_string(),
            raster: Raster { width: number("/frame_width")? as u32, height: number("/frame_height")? as u32 },
            progressive,
            // an interlaced flow has one field in each grain, at twice the frame rate its definition says
            rate_numerator: number("/grain_rate/numerator")? * if progressive { 1 } else { 2 },
            rate_denominator: number("/grain_rate/denominator").unwrap_or(1).max(1),
            transfer_characteristic: definition["transfer_characteristic"].as_str().unwrap_or("SDR").to_string(),
            flow_id,
        })
    }

    /// Errors: why the video functions cannot take this flow's samples.
    pub fn check_samples(&self) -> Result<(), String> {
        if self.media_type != "video/v210" {
            return Err(format!("{} IS NOT SUPPORTED", self.media_type));
        }
        Ok(())
    }

    /// Errors: why a function that takes whole pictures only cannot take this flow.
    pub fn check_picture(&self) -> Result<(), String> {
        self.check_samples()?;
        if !self.progressive {
            return Err("INTERLACED IS NOT SUPPORTED".into());
        }
        Ok(())
    }

    /// What a reply says about this flow.
    pub fn describe(&self) -> Value {
        json!({
            "flow_id": self.flow_id,
            "label": self.label,
            "width": self.raster.width,
            "height": self.raster.height,
            "rate": self.rate_numerator as f64 / self.rate_denominator as f64,
            "scan": if self.progressive { "progressive" } else { "interlaced" },
            "transfer_characteristic": self.transfer_characteristic,
        })
    }

    /// The start of a `gst-launch-1.0` line that reads this flow.
    pub fn source_arguments(&self) -> Vec<String> {
        vec!["-q".into(), "mxlsrc".into(), format!("domain={}", self.domain.display()), format!("video-flow-id={}", self.flow_id)]
    }

    #[cfg(test)]
    pub fn test_picture(flow_id: &str, raster: Raster) -> Flow {
        Flow { flow_id: flow_id.into(), label: "TEST".into(), domain: "/nowhere".into(), media_type: "video/v210".into(), raster, progressive: true, rate_numerator: 25, rate_denominator: 1, transfer_characteristic: "SDR".into() }
    }
}

/// The end of a `gst-launch-1.0` line that writes `flow_id` beside `source`.
pub fn sink_arguments(source: &Flow, flow_id: &str, label: &str) -> Vec<String> {
    vec!["mxlsink".into(), format!("domain={}", source.domain.display()), format!("flow-id={flow_id}"), format!("label={label}"), format!("group-hint={label}:Video")]
}

/// Every video flow under the MXL root, to four folders down, by label.
pub fn flows() -> Vec<Flow> {
    let mut flows = Vec::new();
    let mut folders = vec![(PathBuf::from(wbs_common::shared_memory_base()), 0)];
    while let Some((folder, depth)) = folders.pop() {
        for entry in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            if path.extension().is_some_and(|extension| extension == "mxl-flow") {
                flows.extend(Flow::read(&path));
            } else if depth < 4 {
                folders.push((path, depth + 1));
            }
        }
    }
    flows.sort_by(|first, second| (&first.label, &first.flow_id).cmp(&(&second.label, &second.flow_id)));
    flows
}

/// The head index and the last write time of a flow.
fn head_of(domain: &Path, flow_id: &str) -> Option<(u64, u64)> {
    let bytes = std::fs::read(domain.join(format!("{flow_id}.mxl-flow")).join("data")).ok()?;
    let number = |at: usize| Some(u64::from_le_bytes(bytes.get(at..at + 8)?.try_into().ok()?));
    Some((number(HEAD_INDEX_AT)?, number(WRITE_TIME_AT)?))
}

/// The time in milliseconds between the writes of the same moment on the input and the output. Each side is (head index,
/// last write time in nanoseconds) and its rate (numerator, denominator): an index is a moment of its own flow's rate.
pub fn added_latency(input: (u64, u64), output: (u64, u64), input_rate: (u64, u64), output_rate: (u64, u64)) -> Option<f64> {
    // whole numbers: an index since 1970 times a period does not fit a floating point number exactly
    let moment = |index: u64, numerator: u64, denominator: u64| i128::from(index) * 1_000_000_000 * i128::from(denominator) / i128::from(numerator.max(1));
    let nanoseconds = i128::from(output.1) - i128::from(input.1) - (moment(output.0, output_rate.0, output_rate.1) - moment(input.0, input_rate.0, input_rate.1));
    let milliseconds = nanoseconds as f64 / 1_000_000.0;
    (0.0..1000.0).contains(&milliseconds).then_some(milliseconds)
}

/// How long one picture lasts at a rate of (numerator, denominator) pictures a second.
fn picture_milliseconds(rate: (u64, u64)) -> f64 {
    1000.0 * rate.1 as f64 / rate.0.max(1) as f64
}

/// Reads saved settings beside the Tap log; a missing or bad file gives the defaults.
pub fn load<Settings: DeserializeOwned + Default>(name: &str) -> Settings {
    std::fs::read_to_string(wbs_log::log_path().with_file_name(name)).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default()
}

/// Writes settings beside the Tap log; a write error is ignored.
pub fn save<Settings: Serialize>(name: &str, settings: &Settings) {
    if let Ok(text) = serde_json::to_string(settings) {
        let _ = std::fs::write(wbs_log::log_path().with_file_name(name), text);
    }
}

/// The folders that may hold libmxl, for the GStreamer plugin of a child: that of WBS_MXL_SO, the Tap's own, /opt/mxl.
pub(crate) fn library_path() -> String {
    let mut folders: Vec<PathBuf> = Vec::new();
    folders.extend(std::env::var("WBS_MXL_SO").ok().filter(|path| !path.is_empty()).and_then(|path| Path::new(&path).parent().map(Path::to_path_buf)));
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

/// Keeps one pipeline running as wanted.
pub struct Runner {
    name: String,
    output_flow: &'static str,
    /// True runs the Tap's own program (converter.rs) in place of `gst-launch-1.0`.
    own: bool,
    child: Option<Child>,
    running: Vec<String>,
    /// When the source's flow was made, as the child found it.
    source_made: Option<std::time::SystemTime>,
    pending: Option<Vec<String>>,
    pending_since: Instant,
    stopped_at: Option<Instant>,
    fault: String,
    readings: VecDeque<f64>,
    reported: Option<f64>,
    /// True once this child's own readings have given a figure.
    taken: bool,
    last_head: u64,
    still: u32,
}

impl Runner {
    pub fn new(name: &str, output_flow: &'static str) -> Runner {
        Runner { name: name.into(), output_flow, own: false, child: None, running: Vec::new(), source_made: None, pending: None, pending_since: Instant::now(), stopped_at: None, fault: String::new(), readings: VecDeque::new(), reported: None, taken: false, last_head: 0, still: 0 }
    }

    /// A runner of the Tap's own program.
    pub fn own_program(name: &str, output_flow: &'static str) -> Runner {
        Runner { own: true, ..Runner::new(name, output_flow) }
    }

    /// Says which flow the next child writes. A child that writes another one is stopped first.
    pub fn set_output(&mut self, output_flow: &'static str) {
        if self.output_flow != output_flow {
            self.stop();
            self.running.clear();
            self.output_flow = output_flow;
        }
    }

    /// Holds a child that only waits, in place of a pipeline. Why: a test of a running unit needs no GStreamer.
    #[cfg(all(test, unix))]
    pub fn run_stand_in(&mut self) {
        self.child = Some(Command::new("sleep").arg("60").spawn().expect("sleep"));
    }

    pub fn running(&self) -> bool {
        self.child.is_some()
    }

    pub fn fault(&self) -> String {
        self.fault.clone()
    }

    /// The latency this pipeline adds, in whole milliseconds; it changes only when the measure moves by five or more (by
    /// one picture or more when the rate is changed), and a restart for a changed setting keeps it, so that the audio
    /// delay does not fall back in between.
    pub fn latency_milliseconds(&self) -> Option<f64> {
        self.reported
    }

    fn log_path(&self) -> PathBuf {
        wbs_log::log_path().with_file_name(format!("{}.log", self.name))
    }

    /// Stops the child: an interrupt first, so that it releases its flow.
    fn stop(&mut self) {
        let Some(mut child) = self.child.take() else { return };
        wbs_sys::kill(child.id(), 2);
        let asked = Instant::now();
        while asked.elapsed() < Duration::from_secs(1) {
            if !matches!(child.try_wait(), Ok(None)) {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = child.kill();
        let _ = child.wait();
        self.readings.clear();
        self.taken = false;
    }

    fn start(&mut self, arguments: &[String], source: &Flow) {
        // A flow left by an earlier run keeps its old raster: this identifier is this function's own.
        let _ = std::fs::remove_dir_all(source.domain.join(format!("{}.mxl-flow", self.output_flow)));
        let program = if self.own { std::env::current_exe().ok() } else { launch_program() };
        let Some(launch) = program else {
            self.fault = "NO GSTREAMER (gst-launch-1.0)".into();
            return;
        };
        let log = std::fs::File::create(self.log_path()).map(Stdio::from).unwrap_or_else(|_| Stdio::null());
        let mut command = Command::new(launch);
        command.args(arguments).env("LD_LIBRARY_PATH", library_path()).stdin(Stdio::null()).stdout(Stdio::null()).stderr(log);
        wbs_sys::die_with_parent(&mut command);
        match command.spawn() {
            Ok(child) => {
                self.child = Some(child);
                self.running = arguments.to_vec();
                self.source_made = made(source);
                self.still = 0;
                wbs_log::information("conditioning", &format!("{}: started", self.name));
            }
            Err(error) => self.fault = format!("NOT STARTED: {error}"),
        }
    }

    /// Called twice a second with what should run (None: nothing) and the flow it reads.
    pub fn tick(&mut self, wanted: Option<Vec<String>>, source: Option<&Flow>) {
        if self.pending != wanted {
            self.pending = wanted.clone();
            self.pending_since = Instant::now();
        }
        if let Some(status) = self.child.as_mut().and_then(|child| child.try_wait().ok().flatten()) {
            self.child = None;
            self.stopped_at = Some(Instant::now());
            let said = std::fs::read_to_string(self.log_path()).unwrap_or_default();
            let error = said.lines().find(|line| line.starts_with("ERROR")).unwrap_or("").to_string();
            self.fault = format!("STOPPED ({status}) {error}");
            wbs_log::warn("conditioning", &format!("{}: {}", self.name, self.fault));
            self.readings.clear();
            self.reported = None;
            self.taken = false;
        }
        let (Some(wanted), Some(source)) = (wanted, source) else {
            self.stop();
            self.fault.clear();
            self.reported = None;
            return;
        };
        let changed = self.child.is_some() && self.running != wanted;
        if changed && self.pending_since.elapsed() >= SETTLE {
            self.stop();
        }
        // A source whose writer started again is a new flow under the old identifier: a child still holds the old one.
        if self.child.is_some() && self.source_made != made(source) {
            self.stop();
            self.running.clear();
        }
        if self.child.is_none() && self.pending_since.elapsed() >= SETTLE && (self.running != wanted || self.stopped_at.is_none_or(|at| at.elapsed() >= AGAIN)) {
            self.start(&wanted, source);
            return;
        }
        if self.child.is_some() {
            self.measure(source);
        }
    }

    fn measure(&mut self, source: &Flow) {
        let (Some(input), Some(output)) = (head_of(&source.domain, &source.flow_id), head_of(&source.domain, self.output_flow)) else { return };
        // Two readings with no new picture: the output stands still.
        self.still = if output.0 == self.last_head { self.still + 1 } else { 0 };
        self.last_head = output.0;
        if self.still >= 4 {
            self.fault = "NO OUTPUT".into();
            return;
        }
        self.fault.clear();
        let input_rate = (source.rate_numerator, source.rate_denominator);
        let output_rate = Flow::read(&source.domain.join(format!("{}.mxl-flow", self.output_flow))).map_or(input_rate, |flow| (flow.rate_numerator, flow.rate_denominator));
        let Some(latency) = added_latency(input, output, input_rate, output_rate) else { return };
        self.take(latency, input_rate, output_rate);
    }

    /// Adds one reading and moves the reported figure when the readings say so.
    ///
    /// Why a second rule for a changed rate: whole pictures are repeated or dropped, so the latency of each picture swings
    /// by up to a picture for as long as the pipeline runs. The middle reading would jump from one end of the swing to the
    /// other, and the audio delay with it. The average is held until it is a whole picture away.
    fn take(&mut self, latency: f64, input_rate: (u64, u64), output_rate: (u64, u64)) {
        let converted = u128::from(input_rate.0) * u128::from(output_rate.1) != u128::from(output_rate.0) * u128::from(input_rate.1);
        let wanted = if converted { CONVERTED_READINGS } else { READINGS };
        self.readings.push_back(latency);
        while self.readings.len() > wanted {
            self.readings.pop_front();
        }
        if self.readings.len() < wanted {
            return;
        }
        let (figure, step) = if converted {
            (self.readings.iter().sum::<f64>() / wanted as f64, picture_milliseconds(input_rate).max(picture_milliseconds(output_rate)))
        } else {
            let mut sorted: Vec<f64> = self.readings.iter().copied().collect();
            sorted.sort_by(f64::total_cmp);
            (sorted[wanted / 2], 5.0)
        };
        let moved = self.reported.is_none_or(|reported| (figure - reported).abs() >= step);
        if converted && self.taken {
            if moved {
                // the average is still on its way: take a whole new one before it is reported
                self.readings.clear();
                self.taken = false;
            }
            return;
        }
        // the figure kept over a restart belongs to the old setting: a changed rate replaces it, however near
        if converted || moved {
            self.reported = Some(figure.round());
        }
        self.taken = true;
    }
}

/// When a flow was made (the time of its definition file).
fn made(flow: &Flow) -> Option<std::time::SystemTime> {
    std::fs::metadata(flow.domain.join(format!("{}.mxl-flow", flow.flow_id)).join("flow_def.json")).and_then(|metadata| metadata.modified()).ok()
}

/// `gst-launch-1.0`: WBS_GST_LAUNCH (alone, when it is set), then the search path.
fn launch_program() -> Option<PathBuf> {
    if let Ok(path) = std::env::var("WBS_GST_LAUNCH") {
        let path = PathBuf::from(path.trim());
        return path.is_file().then_some(path);
    }
    let name = if cfg!(windows) { "gst-launch-1.0.exe" } else { "gst-launch-1.0" };
    std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).map(|folder| folder.join(name)).find(|path| path.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_label_adds_nothing_to_the_pipeline() {
        let top = std::env::temp_dir().join(format!("wbs-conditioning-label-{}", std::process::id()));
        let make = |folder: &str| {
            let folder = top.join(folder);
            std::fs::create_dir_all(&folder).unwrap();
            let definition = json!({"format": "urn:x-nmos:format:video", "label": "CAM \" ! filesink location=/tmp/x \\1", "media_type": "video/v210", "frame_width": 640, "frame_height": 360, "grain_rate": {"numerator": 25}});
            std::fs::write(folder.join("flow_def.json"), definition.to_string()).unwrap();
            Flow::read(&folder)
        };
        let flow = make("one.mxl-flow").unwrap();
        let strange = make("two\" ! fakesink.mxl-flow");
        std::fs::remove_dir_all(&top).ok();
        let line = [flow.source_arguments(), sink_arguments(&flow, "out", &flow.label)].concat();
        assert!(line.iter().all(|argument| !argument.contains(['"', '\\'])), "{line:?}");
        assert!(flow.label.starts_with("CAM"));
        assert_eq!(strange, None);
    }

    #[test]
    fn the_latency_is_the_time_between_the_writes_of_one_grain() {
        // 25 pictures a second: the same grain written 12 milliseconds later.
        assert_eq!(added_latency((100, 5_000_000_000), (100, 5_012_000_000), (25, 1), (25, 1)), Some(12.0));
        // The output is one grain behind at the moment of reading: its write is 28 milliseconds before the input's.
        assert_eq!(added_latency((101, 5_040_000_000), (100, 5_012_000_000), (25, 1), (25, 1)), Some(12.0));
        assert_eq!(added_latency((100, 6_000_000_000), (100, 5_000_000_000), (25, 1), (25, 1)), None);
        // Twice the rate: index 200 of the output is the moment of index 100 of the input.
        assert_eq!(added_latency((100, 5_000_000_000), (200, 5_012_000_000), (25, 1), (50, 1)), Some(12.0));
        // Indexes of real size, at a rate of 1001: index 30000 x 1800000 is 1001 x 1800000 seconds after 1970.
        let (index, written) = (30_000 * 1_800_000, 1001 * 1_800_000 * 1_000_000_000);
        assert_eq!(added_latency((index, written), (index, written + 12_000_000), (30_000, 1001), (30_000, 1001)), Some(12.0));
    }

    #[test]
    fn a_changed_rate_reports_one_held_figure() {
        let mut runner = Runner::new("test", "none");
        // 25 pictures a second in, 24 out, as read from a running pipeline: every other reading one picture later.
        for reading in 0..200 {
            runner.take(if reading % 2 == 0 { 19.0 } else { 39.0 }, (25, 1), (24, 1));
            let expected = (reading + 1 >= CONVERTED_READINGS).then_some(29.0);
            assert_eq!(runner.latency_milliseconds(), expected, "reading {reading}");
        }
        // A real change of more than a picture moves it.
        (0..3 * CONVERTED_READINGS).for_each(|_| runner.take(129.0, (25, 1), (24, 1)));
        assert_eq!(runner.latency_milliseconds(), Some(129.0));
        // A restart keeps the figure until the new child has its own, however near the two are.
        runner.readings.clear();
        runner.taken = false;
        assert_eq!(runner.latency_milliseconds(), Some(129.0));
        (0..CONVERTED_READINGS).for_each(|_| runner.take(110.0, (25, 1), (24, 1)));
        assert_eq!(runner.latency_milliseconds(), Some(110.0));
    }

    #[test]
    fn each_flow_is_read_at_its_own_rate() {
        let domain = std::env::temp_dir().join(format!("wbs-latency-test-{}", std::process::id()));
        let write = |flow_id: &str, rate: u64, index: u64, written: u64| {
            let folder = domain.join(format!("{flow_id}.mxl-flow"));
            std::fs::create_dir_all(&folder).expect("folder");
            let mut data = vec![0; WRITE_TIME_AT + 8];
            data[HEAD_INDEX_AT..HEAD_INDEX_AT + 8].copy_from_slice(&index.to_le_bytes());
            data[WRITE_TIME_AT..].copy_from_slice(&written.to_le_bytes());
            std::fs::write(folder.join("data"), data).expect("data");
            let definition = json!({"format": "urn:x-nmos:format:video", "frame_width": 1280, "frame_height": 720, "grain_rate": {"numerator": rate}});
            std::fs::write(folder.join("flow_def.json"), definition.to_string()).expect("definition");
        };
        let source = Flow { domain: domain.clone(), ..Flow::test_picture("input", Raster { width: 1280, height: 720 }) };
        let mut runner = Runner::new("test", "output");
        for reading in 0..CONVERTED_READINGS as u64 {
            write("input", 25, 100 + reading, 5_000_000_000 + reading * 40_000_000);
            write("output", 50, 200 + 2 * reading, 5_012_000_000 + reading * 40_000_000);
            runner.measure(&source);
        }
        std::fs::remove_dir_all(&domain).expect("removed");
        assert_eq!(runner.latency_milliseconds(), Some(12.0));
    }
}
