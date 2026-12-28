// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! SCALER 1-2: aspect ratio, crop, scaling and frame rate of an MXL (Media eXchange Layer) video flow (XTM.WBSps.ca#272,
//! #281).
//!
//! Each unit is one GStreamer child program, `mxlsrc ! videocrop ! videoscale ! mxlsink` (pipeline.rs watches it), with
//! `videorate` when another frame rate is asked (it repeats or drops whole pictures; no motion is made up). conversion.rs
//! gives the steps. Interlaced flows are refused: `mxlsrc` and `mxlsink` carry progressive pictures only. The
//! rectangle comes from crop.rs. A unit reads one flow and writes its own flow beside it; both units may read the same
//! one. A picture whose shape differs from the output raster is scaled with black borders, never stretched.
//!
//! API (Application Programming Interface):
//! - GET  /api/conditioning/scaler: the units, the presets, the sources and the alignment figure
//! - POST /api/conditioning/scaler: {"unit": "sc1", "set": {…}} | {"unit": "sc1", "store": 1} | {"unit": "sc1", "recall": 1}
//!
//! `alignment_milliseconds` is what GANGED DELAY's ALIGNMENT 2 follows (XTM.WBSps.ca#274): the latency the running
//! pipelines really add, measured from the write times of the two flows; 0 when no unit is engaged; null before any
//! unit has a source. The settings are saved in scaler.json beside the Tap log.

use crate::conversion::{plan, Format, PictureRate, Scan, Step};
use crate::crop::{crop_rectangle, fit_rectangle, Raster, Rectangle, ASPECT_RATIOS};
use crate::pipeline::{self, Flow, Runner};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::Duration;

/// The number of scaler units. Why: two outputs can be cut from one input.
pub const UNITS: usize = 2;
/// The number of presets, shared by the units.
pub const PRESETS: usize = 6;
/// The ratio keys: the presets of crop.rs, then the free crop.
pub const RATIOS: &[&str] = &["16:9", "9:16", "4:5", "1:1", "free"];
/// The output raster ring. "source" keeps the size of the input.
pub const RASTERS: &[&str] = &["source", "1920x1080", "1280x720", "3840x2160", "1080x1920", "1080x1350", "1080x1080"];
/// The output frame rate ring. "source" keeps the rate of the input.
pub const RATES: &[&str] = &["source", "24000/1001", "24/1", "25/1", "30000/1001", "30/1", "50/1", "60000/1001", "60/1"];
/// The output flow of each unit. Why: a fixed identifier, so a receiver stays connected over a restart.
pub const OUTPUT_FLOWS: [&str; UNITS] = ["57425343-4c52-4000-8000-000000000001", "57425343-4c52-4000-8000-000000000002"];

/// What is cut out and the size it becomes. Why: a preset stores exactly this.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Framing {
    pub ratio: String,
    pub raster: String,
    /// A key of `RATES`.
    pub rate: String,
    /// The free crop. A zero width or height means the whole picture.
    pub left: u32,
    pub top: u32,
    pub width: u32,
    pub height: u32,
    /// Where a ratio crop is centred, in pixels of the input; none is the middle of the picture.
    pub centre_across: Option<u32>,
    pub centre_down: Option<u32>,
}

impl Default for Framing {
    fn default() -> Self {
        Framing { ratio: "16:9".into(), raster: "source".into(), rate: "source".into(), left: 0, top: 0, width: 0, height: 0, centre_across: None, centre_down: None }
    }
}

/// One unit's settings.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Unit {
    /// The identifier of the input flow; empty when none is chosen.
    pub input: String,
    pub engaged: bool,
    pub framing: Framing,
}

/// What is saved.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub units: Vec<Unit>,
    pub presets: Vec<Option<Framing>>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { units: vec![Unit::default(); UNITS], presets: vec![None; PRESETS] }
    }
}

/// The controls a POST may set.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UnitSet {
    pub input: Option<String>,
    pub engaged: Option<bool>,
    pub ratio: Option<String>,
    pub raster: Option<String>,
    pub rate: Option<String>,
    pub left: Option<f64>,
    pub top: Option<f64>,
    pub width: Option<f64>,
    pub height: Option<f64>,
}

/// The body of a POST.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScalerPost {
    pub unit: String,
    pub set: Option<UnitSet>,
    pub store: Option<usize>,
    pub recall: Option<usize>,
}

/// Reads a POST body whole, before anything changes; gives the unit's position too. Errors: the field that is wrong.
pub fn parse(body: &Value) -> Result<(ScalerPost, usize), String> {
    let body: ScalerPost = serde_json::from_value(body.clone()).map_err(|error| error.to_string())?;
    let position = (0..UNITS).find(|position| body.unit == format!("sc{}", position + 1)).ok_or(format!("unit: {} is not sc1 | sc2", body.unit))?;
    for (name, number) in [("store", body.store), ("recall", body.recall)] {
        if number.is_some_and(|number| !(1..=PRESETS).contains(&number)) {
            return Err(format!("{name}: not a preset from 1 to {PRESETS}"));
        }
    }
    if let Some(set) = &body.set {
        for (name, picked, list) in [("ratio", &set.ratio, RATIOS), ("raster", &set.raster, RASTERS), ("rate", &set.rate, RATES)] {
            if let Some(picked) = picked.as_deref().filter(|picked| !list.contains(picked)) {
                return Err(format!("{name}: {picked} is not {}", list.join(" | ")));
            }
        }
    }
    Ok((body, position))
}

/// The rectangle `framing` cuts out of an `input` raster.
pub fn rectangle_of(framing: &Framing, input: Raster) -> Option<Rectangle> {
    match ASPECT_RATIOS.iter().find(|ratio| ratio.label == framing.ratio) {
        Some(ratio) => crop_rectangle(input, *ratio, framing.centre_across.unwrap_or(input.width / 2), framing.centre_down.unwrap_or(input.height / 2)),
        None => {
            let width = if framing.width == 0 { input.width } else { framing.width };
            let height = if framing.height == 0 { input.height } else { framing.height };
            fit_rectangle(input, Rectangle { left: framing.left, top: framing.top, width, height })
        }
    }
}

/// The size of the output picture: the raster key, or the input's own size.
pub fn output_raster(framing: &Framing, input: Raster) -> Raster {
    let chosen = framing.raster.split_once('x').and_then(|(width, height)| Some(Raster { width: width.parse().ok()?, height: height.parse().ok()? }));
    chosen.unwrap_or(input)
}

/// The rate of the output picture: the rate key, or the input's own rate.
pub fn output_rate(framing: &Framing, input: PictureRate) -> PictureRate {
    let chosen = framing.rate.split_once('/').and_then(|(numerator, denominator)| Some(PictureRate { numerator: numerator.parse().ok()?, denominator: denominator.parse().ok()? }));
    chosen.unwrap_or(input)
}

/// The rate of a flow.
fn rate_of(source: &Flow) -> PictureRate {
    PictureRate { numerator: source.rate_numerator as u32, denominator: source.rate_denominator as u32 }
}

/// The steps a unit does to this source, after its crop.
pub fn steps(framing: &Framing, source: &Flow) -> Vec<Step> {
    let input = Format { raster: source.raster, scan: Scan::Progressive, rate: rate_of(source) };
    plan(input, Format { raster: output_raster(framing, source.raster), scan: Scan::Progressive, rate: output_rate(framing, input.rate) })
}

/// Sets the controls of one unit. `input` is the raster of its source, when the source is there.
///
/// Why: moving a ratio crop keeps the ratio; changing its size leaves the ratio and makes it a free crop.
pub fn set_framing(framing: &mut Framing, set: &UnitSet, input: Option<Raster>) {
    let pixels = |value: f64| value.clamp(0.0, 16384.0).round() as u32;
    let current = input.and_then(|input| rectangle_of(framing, input));
    if let Some(raster) = &set.raster {
        framing.raster = raster.clone();
    }
    if let Some(rate) = &set.rate {
        framing.rate = rate.clone();
    }
    if let Some(ratio) = &set.ratio {
        if ratio == "free" {
            if let Some(current) = current {
                (framing.left, framing.top, framing.width, framing.height) = (current.left, current.top, current.width, current.height);
            }
        }
        framing.ratio = ratio.clone();
    }
    if set.width.is_some() || set.height.is_some() {
        if let (false, Some(current)) = (framing.ratio == "free", current) {
            (framing.left, framing.top, framing.width, framing.height) = (current.left, current.top, current.width, current.height);
        }
        framing.ratio = "free".into();
        framing.width = set.width.map(pixels).unwrap_or(framing.width);
        framing.height = set.height.map(pixels).unwrap_or(framing.height);
    }
    let shown = input.and_then(|input| rectangle_of(framing, input));
    if let Some(left) = set.left.map(pixels) {
        framing.left = left;
        framing.centre_across = shown.map(|shown| left + shown.width / 2).or(framing.centre_across);
    }
    if let Some(top) = set.top.map(pixels) {
        framing.top = top;
        framing.centre_down = shown.map(|shown| top + shown.height / 2).or(framing.centre_down);
    }
}

/// The arguments of one unit's `gst-launch-1.0`. Errors: why this source cannot be scaled.
pub fn arguments(position: usize, unit: &Unit, source: &Flow) -> Result<Vec<String>, String> {
    source.check_picture()?;
    let rectangle = rectangle_of(&unit.framing, source.raster).ok_or("the picture is too small")?;
    let output = output_raster(&unit.framing, source.raster);
    let right = source.raster.width - rectangle.left - rectangle.width;
    let bottom = source.raster.height - rectangle.top - rectangle.height;
    let mut arguments = source.source_arguments();
    arguments.extend([
        "!".into(),
        "videocrop".into(),
        format!("left={}", rectangle.left),
        format!("top={}", rectangle.top),
        format!("right={right}"),
        format!("bottom={bottom}"),
        "!".into(),
        "videoscale".into(),
        "add-borders=true".into(),
        "!".into(),
        format!("video/x-raw,width={},height={},pixel-aspect-ratio=1/1", output.width, output.height),
        "!".into(),
        "videoconvert".into(),
        "!".into(),
        "video/x-raw,format=v210".into(),
        "!".into(),
    ]);
    if steps(&unit.framing, source).contains(&Step::RateConvert) {
        let rate = output_rate(&unit.framing, rate_of(source));
        // Why the limit: after a source stood still, videorate would else write every missed picture at once.
        arguments.extend(["videorate".into(), "max-duplication-time=1000000000".into(), "!".into(), format!("video/x-raw,framerate={}/{}", rate.numerator, rate.denominator), "!".into()]);
    }
    arguments.extend(pipeline::sink_arguments(source, OUTPUT_FLOWS[position], &format!("{} SCALER {}", source.label, position + 1)));
    Ok(arguments)
}

/// The running engine: the settings, one runner for each unit and the flows last seen.
struct Engine {
    settings: Settings,
    runners: Vec<Runner>,
    flows: Vec<Flow>,
}

fn state() -> MutexGuard<'static, Engine> {
    static ENGINE: OnceLock<Mutex<Engine>> = OnceLock::new();
    ENGINE
        .get_or_init(|| {
            let mut settings: Settings = pipeline::load("scaler.json");
            settings.units.resize(UNITS, Unit::default());
            settings.presets.resize(PRESETS, None);
            let runners = (0..UNITS).map(|position| Runner::new(&format!("scaler-sc{}", position + 1), OUTPUT_FLOWS[position])).collect();
            Mutex::new(Engine { settings, runners, flows: pipeline::flows() })
        })
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The source of a unit among the flows.
fn source_of<'a>(flows: &'a [Flow], unit: &Unit) -> Option<&'a Flow> {
    flows.iter().find(|flow| flow.flow_id == unit.input)
}

/// The figure GANGED DELAY follows. See the module documentation.
fn alignment(settings: &Settings, latencies: &[Option<f64>]) -> Option<f64> {
    if settings.units.iter().all(|unit| unit.input.is_empty()) {
        return None;
    }
    Some(settings.units.iter().zip(latencies).filter(|(unit, _)| unit.engaged).filter_map(|(_, latency)| *latency).fold(0.0, f64::max))
}

fn reply(engine: &Engine) -> Value {
    let latencies: Vec<Option<f64>> = engine.runners.iter().map(Runner::latency_milliseconds).collect();
    let units: Vec<Value> = engine
        .settings
        .units
        .iter()
        .enumerate()
        .map(|(position, unit)| {
            let source = source_of(&engine.flows, unit);
            let rectangle = source.and_then(|source| rectangle_of(&unit.framing, source.raster)).unwrap_or(Rectangle { left: unit.framing.left, top: unit.framing.top, width: unit.framing.width, height: unit.framing.height });
            let output = source.map(|source| output_raster(&unit.framing, source.raster));
            let runner = &engine.runners[position];
            let rate = source.map(|source| output_rate(&unit.framing, rate_of(source)));
            // What the running output flow says it is: the read-back of the conversion.
            let written = source.filter(|_| runner.running()).and_then(|source| Flow::read(&source.domain.join(format!("{}.mxl-flow", OUTPUT_FLOWS[position]))));
            let fault = match (unit.engaged, source) {
                (false, _) => String::new(),
                (true, None) => "NO SOURCE".into(),
                (true, Some(source)) => source.check_picture().err().unwrap_or_else(|| runner.fault()),
            };
            json!({
                "name": format!("SCALER {}", position + 1),
                "input": unit.input,
                "engaged": unit.engaged,
                "ratio": unit.framing.ratio,
                "raster": unit.framing.raster,
                "left": rectangle.left,
                "top": rectangle.top,
                "width": rectangle.width,
                "height": rectangle.height,
                "source": source.map(Flow::describe),
                "output_flow": OUTPUT_FLOWS[position],
                "output_width": output.map(|output| output.width),
                "output_height": output.map(|output| output.height),
                "rate": unit.framing.rate,
                "output_rate": rate.map(|rate| f64::from(rate.numerator) / f64::from(rate.denominator.max(1))),
                // no steps for a source the unit refuses: the fault says why
                "steps": source.filter(|source| source.check_picture().is_ok()).map(|source| steps(&unit.framing, source).iter().map(|step| format!("{step:?}")).collect::<Vec<_>>()),
                "written": written.as_ref().map(Flow::describe),
                "running": runner.running(),
                "latency_milliseconds": latencies[position],
                "fault": fault,
            })
        })
        .collect();
    json!({
        "units": units,
        "presets": engine.settings.presets,
        "sources": engine.flows.iter().filter(|flow| flow.check_picture().is_ok()).map(Flow::describe).collect::<Vec<_>>(),
        "ratios": RATIOS,
        "rasters": RASTERS,
        "rates": RATES,
        "alignment_milliseconds": alignment(&engine.settings, &latencies),
    })
}

/// Gives GET /api/conditioning/scaler.
pub fn status() -> Value {
    reply(&state())
}

/// Applies POST /api/conditioning/scaler, saves, gives the new GET reply.
pub fn post(body: &Value) -> Result<Value, String> {
    let (body, position) = parse(body)?;
    let flows = pipeline::flows();
    let mut engine = state();
    engine.flows = flows;
    let input_of = |engine: &Engine| source_of(&engine.flows, &engine.settings.units[position]).map(|source| source.raster);
    if let Some(number) = body.recall {
        let framing = engine.settings.presets[number - 1].clone().ok_or(format!("recall: preset {number} is empty"))?;
        engine.settings.units[position].framing = framing;
    }
    if let Some(set) = &body.set {
        if let Some(input) = &set.input {
            if input == OUTPUT_FLOWS[position] {
                return Err("input: a scaler cannot read its own output".into());
            }
            engine.settings.units[position].input = input.clone();
        }
        let input = input_of(&engine);
        let unit = &mut engine.settings.units[position];
        set_framing(&mut unit.framing, set, input);
        unit.engaged = set.engaged.unwrap_or(unit.engaged);
    }
    if let Some(number) = body.store {
        engine.settings.presets[number - 1] = Some(engine.settings.units[position].framing.clone());
    }
    pipeline::save("scaler.json", &engine.settings);
    Ok(reply(&engine))
}

/// Starts the thread that runs the pipelines. A second call does nothing.
///
/// Why: the thread lives as long as the Tap, so the children it starts stop with the Tap.
pub fn start() {
    static STARTED: OnceLock<()> = OnceLock::new();
    if STARTED.set(()).is_err() {
        return;
    }
    wbs_plugin::spawn_named("cond-scale", || loop {
        let flows = pipeline::flows();
        {
            let mut engine = state();
            engine.flows = flows;
            for position in 0..UNITS {
                let unit = engine.settings.units[position].clone();
                let source = source_of(&engine.flows, &unit).filter(|_| unit.engaged).cloned();
                let wanted = source.as_ref().and_then(|source| arguments(position, &unit, source).ok());
                engine.runners[position].tick(wanted, source.as_ref());
            }
        }
        std::thread::sleep(Duration::from_millis(500));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const HIGH_DEFINITION: Raster = Raster { width: 1920, height: 1080 };

    fn set(values: Value) -> UnitSet {
        serde_json::from_value(values).expect("controls")
    }

    #[test]
    fn a_ratio_key_cuts_the_middle_and_moving_it_keeps_the_ratio() {
        let mut framing = Framing::default();
        set_framing(&mut framing, &set(json!({"ratio": "9:16"})), Some(HIGH_DEFINITION));
        assert_eq!(rectangle_of(&framing, HIGH_DEFINITION), Some(Rectangle { left: 656, top: 0, width: 608, height: 1080 }));
        set_framing(&mut framing, &set(json!({"left": 100})), Some(HIGH_DEFINITION));
        assert_eq!(framing.ratio, "9:16");
        assert_eq!(rectangle_of(&framing, HIGH_DEFINITION).map(|rectangle| rectangle.left), Some(100));
    }

    #[test]
    fn a_size_knob_makes_a_free_crop_from_what_is_shown() {
        let mut framing = Framing { ratio: "1:1".into(), ..Default::default() };
        set_framing(&mut framing, &set(json!({"width": 800})), Some(HIGH_DEFINITION));
        assert_eq!(framing.ratio, "free");
        assert_eq!(rectangle_of(&framing, HIGH_DEFINITION), Some(Rectangle { left: 420, top: 0, width: 800, height: 1080 }));
    }

    #[test]
    fn the_pipeline_cuts_the_rectangle_and_scales_to_the_raster() {
        let source = Flow::test_picture("aaaaaaaa-0000-4000-8000-000000000000", HIGH_DEFINITION);
        let unit = Unit { input: source.flow_id.clone(), engaged: true, framing: Framing { ratio: "9:16".into(), raster: "1080x1920".into(), ..Default::default() } };
        let line = arguments(0, &unit, &source).expect("arguments").join(" ");
        assert!(line.contains("videocrop left=656 top=0 right=656 bottom=0"), "{line}");
        assert!(line.contains("width=1080,height=1920"), "{line}");
        assert!(line.contains(&format!("flow-id={}", OUTPUT_FLOWS[0])), "{line}");
        let interlaced = Flow { progressive: false, ..source };
        assert!(arguments(0, &unit, &interlaced).is_err());
    }

    #[test]
    fn a_rate_key_adds_a_rate_converter_only_when_the_rate_differs() {
        let source = Flow::test_picture("aaaaaaaa-0000-4000-8000-000000000000", HIGH_DEFINITION);
        let mut unit = Unit { input: source.flow_id.clone(), engaged: true, framing: Framing::default() };
        for (rate, expected) in [("source", vec![]), ("25/1", vec![]), ("50/1", vec![Step::RateConvert])] {
            set_framing(&mut unit.framing, &set(json!({"rate": rate})), Some(HIGH_DEFINITION));
            assert_eq!(steps(&unit.framing, &source), expected, "{rate}");
            let line = arguments(0, &unit, &source).expect("arguments").join(" ");
            assert_eq!(line.contains("videorate max-duplication-time=1000000000 ! video/x-raw,framerate=50/1 !"), rate == "50/1", "{line}");
        }
        assert!(parse(&json!({"unit": "sc1", "set": {"rate": "12/1"}})).is_err());
        let saved: Framing = serde_json::from_value(json!({"ratio": "1:1"})).expect("a preset saved before the rate ring");
        assert_eq!(saved.rate, "source");
    }

    /// Every pair of rasters, at two rate pairs, and every rate of the ring from three input rates, through the real
    /// programs on a private folder of flows: the output flow says the raster and rate asked and carries that many
    /// pictures. Needs `gst-launch-1.0`, its MXL (Media eXchange Layer) plugin and libmxl:
    /// `WBS_MXL_SO=<folder>/libmxl.so cargo test -p wbs-x-conditioning -- --ignored every_raster_pair --nocapture`.
    #[test]
    #[ignore = "needs GStreamer, its MXL plugin and libmxl"]
    fn every_raster_pair_through_the_real_pipeline() {
        use std::process::{Child, Command, Stdio};
        /// Stops a child when it goes out of scope, a failed assertion too.
        struct Stopped(Child);
        impl Drop for Stopped {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        const SOURCE: &str = "aaaaaaaa-0000-4000-8000-000000000000";
        let domain = std::path::PathBuf::from(format!("/dev/shm/wbs-scaler-test-{}", std::process::id()));
        std::fs::create_dir_all(&domain).expect("a private folder of flows");
        let launch = |arguments: &[String]| Stopped(Command::new("gst-launch-1.0").args(arguments).env("LD_LIBRARY_PATH", pipeline::library_path()).stdin(Stdio::null()).stdout(Stdio::null()).spawn().expect("gst-launch-1.0"));
        let rasters = [Raster { width: 1280, height: 720 }, HIGH_DEFINITION, Raster { width: 3840, height: 2160 }];
        let mut failures = Vec::new();
        let rate_inputs = [(HIGH_DEFINITION, (30_000, 1001)), (HIGH_DEFINITION, (50, 1))];
        for (input, from) in rasters.map(|input| (input, (25, 1))).into_iter().chain(rate_inputs) {
            let mut source_line: Vec<String> = ["-q", "videotestsrc", "is-live=true", "!"].map(String::from).to_vec();
            source_line.push(format!("video/x-raw,format=v210,width={},height={},framerate={}/{}", input.width, input.height, from.0, from.1));
            let source = Flow { domain: domain.clone(), rate_numerator: from.0, rate_denominator: from.1, ..Flow::test_picture(SOURCE, input) };
            source_line.push("!".into());
            source_line.extend(pipeline::sink_arguments(&source, SOURCE, "TEST"));
            let _ = std::fs::remove_dir_all(domain.join(format!("{SOURCE}.mxl-flow")));
            let _writer = launch(&source_line);
            std::thread::sleep(Duration::from_secs(2));
            let mut cases: Vec<(Raster, &str)> = Vec::new();
            if from == (25, 1) {
                cases.extend(rasters.iter().flat_map(|output| [(*output, "source"), (*output, "50/1")]));
            }
            if input == HIGH_DEFINITION {
                cases.extend(RATES.iter().map(|rate| (HIGH_DEFINITION, *rate)));
            }
            for (output, rate) in cases {
                let framing = Framing { raster: format!("{}x{}", output.width, output.height), rate: rate.into(), ..Default::default() };
                let wanted = output_rate(&framing, rate_of(&source));
                let unit = Unit { input: SOURCE.into(), engaged: true, framing };
                let folder = domain.join(format!("{}.mxl-flow", OUTPUT_FLOWS[0]));
                let _ = std::fs::remove_dir_all(&folder);
                let _scaler = launch(&arguments(0, &unit, &source).expect("arguments"));
                std::thread::sleep(Duration::from_secs(3));
                let head = || std::fs::read(folder.join("data")).ok().and_then(|bytes| Some(u64::from_le_bytes(bytes.get(200..208)?.try_into().ok()?)));
                let (before, since) = (head(), std::time::Instant::now());
                std::thread::sleep(Duration::from_secs(2));
                let pictures = head().zip(before).map(|(after, before)| after.saturating_sub(before) as f64 / since.elapsed().as_secs_f64());
                let written = Flow::read(&folder).map(|flow| (flow.raster, rate_of(&flow)));
                let expected = f64::from(wanted.numerator) / f64::from(wanted.denominator);
                println!("{}x{} {}/{} -> {}x{} {}/{}: flow {written:?}, pictures a second {pictures:?}", input.width, input.height, from.0, from.1, output.width, output.height, wanted.numerator, wanted.denominator);
                if written != Some((output, wanted)) || pictures.is_none_or(|pictures| (pictures - expected).abs() > expected / 5.0) {
                    failures.push((input, from, output, rate));
                }
            }
        }
        let _ = std::fs::remove_dir_all(&domain);
        assert!(failures.is_empty(), "failed: {failures:?}");
    }

    #[test]
    fn the_reply_gives_the_rate_and_the_steps_only_for_a_source_it_takes() {
        let source = Flow::test_picture("aaaaaaaa-0000-4000-8000-000000000000", HIGH_DEFINITION);
        let mut settings = Settings::default();
        settings.units[0] = Unit { input: source.flow_id.clone(), engaged: true, framing: Framing { rate: "50/1".into(), ..Default::default() } };
        let mut engine = Engine { settings, runners: OUTPUT_FLOWS.iter().map(|flow| Runner::new("test", flow)).collect(), flows: vec![source] };
        let answer = reply(&engine);
        assert_eq!(answer["rates"], json!(RATES));
        assert_eq!(answer["units"][0]["rate"], "50/1");
        assert_eq!(answer["units"][0]["output_rate"], 50.0);
        assert_eq!(answer["units"][0]["steps"], json!(["RateConvert"]));
        assert_eq!(answer["units"][0]["written"], Value::Null);
        assert_eq!(answer["sources"][0]["rate"], 25.0);
        engine.flows[0].progressive = false;
        let answer = reply(&engine);
        assert_eq!(answer["units"][0]["steps"], Value::Null);
        assert_eq!(answer["units"][0]["fault"], "INTERLACED IS NOT SUPPORTED");
    }

    #[test]
    fn the_alignment_figure_follows_the_engaged_units() {
        let mut settings = Settings::default();
        assert_eq!(alignment(&settings, &[None, None]), None);
        settings.units[0].input = "a".into();
        assert_eq!(alignment(&settings, &[Some(12.0), None]), Some(0.0));
        settings.units[0].engaged = true;
        assert_eq!(alignment(&settings, &[Some(12.0), Some(40.0)]), Some(12.0));
    }

    #[test]
    fn a_wrong_body_changes_nothing() {
        assert!(parse(&json!({"unit": "sc3"})).is_err());
        assert!(parse(&json!({"unit": "sc1", "recall": 7})).is_err());
        assert!(parse(&json!({"unit": "sc1", "set": {"ratio": "3:2"}})).is_err());
        assert!(parse(&json!({"unit": "sc1", "set": {"zoom": 2}})).is_err());
        assert_eq!(parse(&json!({"unit": "sc2", "set": {"engaged": true}})).map(|(_, position)| position), Ok(1));
    }
}
