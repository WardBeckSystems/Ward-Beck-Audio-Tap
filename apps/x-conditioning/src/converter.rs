// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The program that converts one MXL (Media eXchange Layer) video flow between SDR (Standard Dynamic Range) and HDR
//! (High Dynamic Range): `ward-beck-audio-tap --convert-dynamic-range <job>` (XTM.WBSps.ca#273).
//!
//! It reads each grain of the input, converts it with a table (tables.rs) and writes it at the same grain index, so
//! picture and time stay together. A job with no table copies the picture (bypass).
//!
//! Why a separate process: the Tap plays live audio. Picture work runs outside it and stops with it (pipeline.rs
//! starts, watches and stops it). Unix only.

use crate::tables::{line_bytes, LookUpTable, Settings};
#[cfg(unix)]
use std::path::Path;
#[cfg(unix)]
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(unix)]
use std::time::Duration;

/// The threads that share the lines of one picture.
#[cfg(unix)]
const THREADS: usize = 4;

/// What one converter process does, as the words after `--convert-dynamic-range`.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct Job {
    pub domain: String,
    pub input_flow: String,
    pub output_flow: String,
    pub label: String,
    /// The name of the output's coding and colour, as its flow definition says them.
    pub transfer_characteristic: String,
    pub colorspace: String,
    /// None copies the picture.
    pub table: Option<TableJob>,
}

/// `tables::Settings` in words, so that a job can be written as text.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TableJob {
    pub input: String,
    pub output: String,
    pub table: String,
    pub gain: f64,
    pub knee: f64,
    pub peak: f64,
}

impl TableJob {
    pub fn settings(&self) -> Settings {
        use crate::tables::{Coding, Table};
        let coding = |name: &str| match name {
            "PQ" => Coding::PerceptualQuantizer,
            "HLG" => Coding::HybridLogGamma,
            _ => Coding::Standard,
        };
        let table = if self.table == "BT.2408" { Table::ReferenceWhite } else { Table::RollOff };
        Settings { input: coding(&self.input), output: coding(&self.output), table, gain: self.gain, knee: self.knee, peak: self.peak }
    }
}

/// Converts a whole v210 picture, its lines shared among threads.
pub fn convert_picture(table: &LookUpTable, input: &[u8], output: &mut [u8], width: usize, threads: usize) {
    let line = line_bytes(width);
    let lines = (output.len().min(input.len()) / line).max(1);
    let share = lines.div_ceil(threads.max(1)) * line;
    std::thread::scope(|scope| {
        for (input, output) in input.chunks(share).zip(output.chunks_mut(share)) {
            scope.spawn(move || {
                for (input, output) in input.chunks_exact(line).zip(output.chunks_exact_mut(line)) {
                    table.convert_line(input, output, width);
                }
            });
        }
    });
}

#[cfg(unix)]
static STOP: AtomicBool = AtomicBool::new(false);

#[cfg(unix)]
extern "C" fn stop(_signal: libc::c_int) {
    STOP.store(true, Ordering::Relaxed);
}

/// Runs one job until the process is told to stop. Gives the exit code. Errors go to the standard error as `ERROR …`.
pub fn run(arguments: &[String]) -> i32 {
    let outcome = arguments.first().ok_or_else(|| "no job".to_string()).and_then(|text| serde_json::from_str::<Job>(text).map_err(|error| error.to_string())).and_then(|job| work(&job));
    match outcome {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("ERROR {error}");
            1
        }
    }
}

#[cfg(not(unix))]
fn work(_job: &Job) -> Result<(), String> {
    Err("the MXL SDK is for Linux and macOS".into())
}

#[cfg(unix)]
fn work(job: &Job) -> Result<(), String> {
    let width_of = |definition: &serde_json::Value| definition["frame_width"].as_u64().ok_or("the input has no frame width").map(|width| width as usize);
    let table = job.table.as_ref().map(|table| LookUpTable::new(&table.settings()));
    follow(
        &job.domain,
        &job.input_flow,
        |definition| {
            let width = width_of(definition)?;
            definition["id"] = job.output_flow.clone().into();
            definition["label"] = job.label.clone().into();
            definition["tags"]["urn:x-nmos:tag:grouphint/v1.0"] = serde_json::json!([format!("{}:Video", job.label)]);
            definition["transfer_characteristic"] = job.transfer_characteristic.clone().into();
            definition["colorspace"] = job.colorspace.clone().into();
            Ok(width)
        },
        |width, _index, input, output| match &table {
            Some(table) => convert_picture(table, input, output, *width, THREADS),
            None => {
                let length = output.len().min(input.len());
                output[..length].copy_from_slice(&input[..length]);
            }
        },
    )
}

/// Reads each grain of `input_flow` and writes a grain of a new flow at the same grain index until the process is told
/// to stop. `define` changes a copy of the input's flow definition into the output's and gives what `convert` needs;
/// `convert` gets that, the grain index, the grain read and the grain to write.
///
/// Why: the grain index is the time of the picture, so picture and time stay together through every such program.
#[cfg(unix)]
pub(crate) fn follow<Facts>(
    domain: &str,
    input_flow: &str,
    define: impl FnOnce(&mut serde_json::Value) -> Result<Facts, String>,
    convert: impl Fn(&Facts, u64, &[u8], &mut [u8]),
) -> Result<(), String> {
    // SAFETY: the handler only stores a flag.
    unsafe {
        libc::signal(libc::SIGINT, stop as *const () as libc::sighandler_t);
        libc::signal(libc::SIGTERM, stop as *const () as libc::sighandler_t);
    }
    let text = |error: mxl::Error| error.to_string();
    let library = std::env::var("WBS_MXL_SO").ok().filter(|path| !path.is_empty()).unwrap_or_else(|| format!("{}mxl{}", std::env::consts::DLL_PREFIX, std::env::consts::DLL_SUFFIX));
    let api = mxl::load_api(&library).map_err(text)?;
    let instance = mxl::MxlInstance::new(api, domain, "").map_err(text)?;
    let definition_path = Path::new(domain).join(format!("{input_flow}.mxl-flow")).join("flow_def.json");
    let mut definition: serde_json::Value = std::fs::read_to_string(definition_path).map_err(|error| error.to_string()).and_then(|text| serde_json::from_str(&text).map_err(|error| error.to_string()))?;
    let facts = define(&mut definition)?;
    let reader = instance.create_flow_reader(input_flow).map_err(text)?.to_grain_reader().map_err(text)?;
    let (writer, _, _) = instance.create_flow_writer(&definition.to_string(), None).map_err(text)?;
    let writer = writer.to_grain_writer().map_err(text)?;
    let head = || reader.get_runtime_info().map(|runtime| runtime.headIndex);
    let mut next = head().map_err(text)?;
    while !STOP.load(Ordering::Relaxed) {
        let Ok(grain) = reader.get_complete_grain(next, Duration::from_millis(200)) else {
            // Not written yet, or already gone: go on from the newest one when this program fell behind.
            let newest = head().map_err(text)?;
            if newest > next + 2 {
                next = newest;
            }
            std::thread::sleep(Duration::from_millis(1));
            continue;
        };
        let mut access = writer.open_grain(next).map_err(text)?;
        convert(&facts, next, grain.payload, access.payload_mut());
        let slices = access.total_slices();
        access.commit(slices).map_err(text)?;
        next += 1;
    }
    drop(writer);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A job survives being written as text, and the threads convert the same picture as one thread.
    #[test]
    fn threads_change_nothing() {
        let table = TableJob { input: "SDR".into(), output: "PQ".into(), table: "BT.2408".into(), gain: 0.0, knee: 0.5, peak: 1000.0 };
        let job = Job { domain: "d".into(), input_flow: "i".into(), output_flow: "o".into(), label: "A B".into(), transfer_characteristic: "PQ".into(), colorspace: "BT2020".into(), table: Some(table.clone()) };
        assert_eq!(serde_json::from_str::<Job>(&serde_json::to_string(&job).unwrap()).unwrap().table, Some(table.clone()));
        let looked_up = LookUpTable::new(&table.settings());
        let (width, height) = (96, 9);
        let input: Vec<u8> = (0..line_bytes(width) * height).map(|position| (position % 61) as u8).collect();
        let (mut one, mut four) = (vec![0; input.len()], vec![0; input.len()]);
        convert_picture(&looked_up, &input, &mut one, width, 1);
        convert_picture(&looked_up, &input, &mut four, width, 4);
        assert!(one == four && one != input);
    }

    /// How long one 1920 x 1080 picture takes. Run it with `--release -- --ignored --nocapture`.
    #[test]
    #[ignore = "a measure, not a check"]
    fn time_of_a_picture() {
        let table = LookUpTable::new(&TableJob { input: "PQ".into(), output: "SDR".into(), table: "BT.2390".into(), gain: 0.0, knee: 0.5, peak: 1000.0 }.settings());
        let input: Vec<u8> = (0..line_bytes(1920) * 1080).map(|position| (position % 251) as u8).collect();
        let mut output = vec![0; input.len()];
        let start = std::time::Instant::now();
        for _ in 0..50 {
            convert_picture(&table, &input, &mut output, 1920, 4);
        }
        println!("{:?} for each picture", start.elapsed() / 50);
    }
}
