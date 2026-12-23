// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! `ward-beck-spectrolith`: the spectrolith worker (GPU (Graphics Processing Unit) audit R.1, Tap #36).
//!
//! Every 20 milliseconds grain it reads the new samples of every MXL (Media eXchange Layer) flow ring (planar f32 in `/dev/shm/mxl`), puts them all
//! into one upload, and runs the BS.1770 meter of every channel and the spectrum of the first flows in one batch:
//! `wbs_gpu::gpu::GrainPlan` on the GPU, `wbs_gpu::cpu::Grain` when `Gpu::new()` gives None (or `--cpu`). It writes
//! the meter values (M, S, I, peak, true peak) of every flow and the spectra into the data ring `spectrolith.ring` (the layout is
//! apps/spectrolith/src/format.rs). A tick that passed while a late grain ran is dropped, not queued (tick.rs).
//!
//! The Tap's spectrolith plugin (apps/spectrolith, the install option `"spectrolith": true` / WBS_SPECTROLITH=1) runs
//! it as a child and serves the ring at /api/spectrolith.
//!
//! ```text
//! `ward-beck-spectrolith [--shm DIR] [--out DIR] [--spectra N] [--cpu] [--secs S] [--stall EVERY:MS]`
//! `ward-beck-spectrolith synth --dir DIR [--flows 1000] [--channels 2] [--secs S]`   the measurement's rings
//! ward-beck-spectrolith --probe                                                       which path would run
//! ```
//!
//! Defaults: `--shm` WBS_SPECTROLITH_SHM, else WBS_SHM_BASE, else /dev/shm/mxl; `--out` WBS_SPECTROLITH_OUT, else
//! `wbs-spectrolith` beside the shared memory folder; `--spectra` WBS_SPECTROLITH_SPECTRA, else 16 flows; `--cpu`
//! WBS_SPECTROLITH_CPU=1. `--stall EVERY:MS` sleeps `MS` milliseconds inside every `EVERY`-th grain (the late-grain test). Only 48 kHz flows
//! are metered (the house rate; one K-weighting for the batch).

#[path = "../../src/format.rs"]
#[allow(dead_code)]
mod format;
mod loud;
mod out;
mod rings;
mod tick;

use format::{BINS, NONE, RECORD};
use loud::Loud;
use rings::Flow;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tick::{Step, Tick};
use wbs_gpu::{GrainSink, FRAME, METER};

const GRAIN: Duration = Duration::from_millis(20);
const RATE: u32 = 48_000;
/// How often the worker writes its timing line to the log. Why: fewer than sixty lines an hour (Tap #98); the live
/// counts are in the data ring.
const REPORT_EVERY: Duration = Duration::from_secs(120);

/// The path that runs the grains. Why: the GPU when there is one, else the CPU (Central Processing Unit); the same calls for both.
enum Backend {
    #[cfg(feature = "gpu")]
    Gpu(wbs_gpu::gpu::GrainPlan<'static>),
    Cpu(wbs_gpu::cpu::Grain),
}

#[cfg(feature = "gpu")]
fn gpu() -> Option<&'static wbs_gpu::gpu::Gpu> {
    static GPU: std::sync::OnceLock<Option<wbs_gpu::gpu::Gpu>> = std::sync::OnceLock::new();
    GPU.get_or_init(wbs_gpu::gpu::Gpu::new).as_ref()
}

impl Backend {
    /// A backend for `c` meter channels and `s` spectra. Why: made again when the list of flows changes.
    fn new(channel_count: usize, spectrum_count: usize, cpu: bool) -> Backend {
        #[cfg(feature = "gpu")]
        if !cpu {
            if let Some(device) = gpu() {
                return Backend::Gpu(wbs_gpu::gpu::GrainPlan::new(device, channel_count, spectrum_count, RATE as f64));
            }
        }
        let _ = cpu;
        Backend::Cpu(wbs_gpu::cpu::Grain::new(channel_count, spectrum_count, RATE as f64))
    }

    fn is_gpu(&self) -> bool {
        !matches!(self, Backend::Cpu(_))
    }

    fn name(&self) -> String {
        match self {
            #[cfg(feature = "gpu")]
            Backend::Gpu(_) => gpu().map(|device| device.name.clone()).unwrap_or_default(),
            Backend::Cpu(_) => "CPU".into(),
        }
    }

    fn run(&mut self, fill: impl FnOnce(&mut dyn GrainSink), meters: &mut [f32], mags: &mut [f32]) {
        match self {
            #[cfg(feature = "gpu")]
            Backend::Gpu(plan) => plan.run(fill, meters, mags),
            Backend::Cpu(grain) => grain.run(fill, meters, mags),
        }
    }
}

/// One metered flow: its ring, its loudness, its channel weights, its first meter channel in the grain.
struct Track {
    flow: Flow,
    loud: Loud,
    weights: Vec<f32>,
    first: usize,
    frames: usize,
    integrated: f32,
}

/// The settings from the command line and the environment.
struct Configuration {
    shared_memory: PathBuf,
    out: PathBuf,
    spectra: usize,
    cpu: bool,
    seconds: f64,
    stall: Option<(u64, u64)>,
}

fn argument(arguments: &[String], key: &str) -> Option<String> {
    arguments.iter().position(|candidate| candidate == key).and_then(|index| arguments.get(index + 1).cloned())
}

fn environment(key: &str) -> Option<String> {
    std::env::var(key).ok().filter(|value| !value.trim().is_empty())
}

fn configuration(arguments: &[String]) -> Configuration {
    let shared_memory = PathBuf::from(argument(arguments, "--shm").or_else(|| environment("WBS_SPECTROLITH_SHM")).or_else(|| environment("WBS_SHM_BASE")).unwrap_or_else(|| "/dev/shm/mxl".into()));
    let out = argument(arguments, "--out").or_else(|| environment("WBS_SPECTROLITH_OUT")).map(PathBuf::from).unwrap_or_else(|| shared_memory.parent().unwrap_or(Path::new("/tmp")).join("wbs-spectrolith"));
    let spectra = argument(arguments, "--spectra").or_else(|| environment("WBS_SPECTROLITH_SPECTRA")).and_then(|value| value.parse().ok()).unwrap_or(16);
    let cpu = arguments.iter().any(|candidate| candidate == "--cpu") || environment("WBS_SPECTROLITH_CPU").is_some_and(|value| value == "1");
    let seconds = argument(arguments, "--secs").and_then(|value| value.parse().ok()).unwrap_or(0.0);
    let stall = argument(arguments, "--stall").and_then(|value| {
        let (every, milliseconds) = value.split_once(':')?;
        Some((every.parse().ok()?, milliseconds.parse().ok()?))
    });
    Configuration { shared_memory, out, spectra, cpu, seconds, stall }
}

fn tai_nanoseconds() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|duration| duration.as_nanos() as u64).unwrap_or(0) + 37_000_000_000
}

/// Opens one ring for metering. None: it cannot be read, or it is not at the house rate.
fn metered(directory: &Path, domain: &str, id: &str) -> Option<Flow> {
    Flow::open(directory, domain, id).filter(|opened| opened.rate == RATE)
}

/// The folders under `shared_memory` that `rebuild` would keep, in its order: those already `open`, and every other ring
/// that opens now. Why: the list of flows changed only when this differs from `open`. A ring that is refused (another
/// rate, unreadable) is on disk at every scan; comparing the scan itself with the open flows rebuilt the backend every
/// 2 seconds (Tap #98). A ring that was not ready at one scan is taken at a later one.
fn meterable(shared_memory: &Path, open: &[PathBuf]) -> Vec<PathBuf> {
    rings::scan(shared_memory)
        .into_iter()
        .filter(|(directory, domain, id)| open.contains(directory) || metered(directory, domain, id).is_some())
        .map(|(directory, ..)| directory)
        .collect()
}

/// Makes the tracks for the rings under `shared_memory`, keeping the state of the ones already open. Why: a rescan must not
/// reset the loudness of the flows that stay.
fn rebuild(shared_memory: &Path, old: Vec<Track>) -> Vec<Track> {
    let mut old: std::collections::HashMap<PathBuf, Track> = old.into_iter().map(|track| (track.flow.directory.clone(), track)).collect();
    let mut out = Vec::new();
    let mut first = 0;
    for (directory, domain, id) in rings::scan(shared_memory) {
        let track = match old.remove(&directory) {
            Some(kept) => Some(kept),
            None => metered(&directory, &domain, &id).map(|flow| Track {
                loud: Loud::new(flow.rate),
                weights: loud::weights(flow.channels),
                flow,
                first: 0,
                frames: 0,
                integrated: NONE,
            }),
        };
        if let Some(mut track_found) = track {
            track_found.first = first;
            first += track_found.flow.channels;
            out.push(track_found);
        }
    }
    out
}

fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    if arguments.first().map(String::as_str) == Some("synth") {
        let directory = PathBuf::from(argument(&arguments, "--dir").expect("synth --dir DIR"));
        let flows = argument(&arguments, "--flows").and_then(|value| value.parse().ok()).unwrap_or(1000);
        let channels = argument(&arguments, "--channels").and_then(|value| value.parse().ok()).unwrap_or(2);
        let seconds = argument(&arguments, "--secs").and_then(|value| value.parse().ok()).unwrap_or(0.0);
        if let Err(error) = rings::synthesize(&directory, flows, channels, seconds) {
            eprintln!("synth: {error}");
            std::process::exit(1);
        }
        return;
    }
    let configuration = configuration(&arguments);
    if arguments.iter().any(|argument| argument == "--probe") {
        let probe = Backend::new(1, 0, configuration.cpu);
        println!("{{\"gpu\":{},\"name\":\"{}\"}}", probe.is_gpu(), probe.name().replace('"', "'"));
        return;
    }
    run(configuration);
}

/// The grain loop. Why: see the file comment.
fn run(configuration: Configuration) {
    let started = Instant::now();
    let mut tick = Tick::new(GRAIN);
    let mut tracks: Vec<Track> = Vec::new();
    let mut backend: Option<Backend> = None;
    let mut out: Option<out::Out> = None;
    let (mut meters, mut magnitudes, mut records, mut spectra) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let mut mono = Vec::with_capacity(FRAME);
    let (mut generation, mut last_scan) = (0u64, None::<Instant>);
    let (mut grains, mut drops, mut late, mut skipped) = (0u64, 0u64, 0u64, 0u64);
    let (mut busy_maximum, mut busy_sum, mut lag_maximum) = (0u64, 0u64, 0u64);
    // the work of each grain in 0.1 milliseconds bins (the report's p50 / p99), since the last report
    let mut histogram = vec![0u32; 2001];
    let mut last_report = Instant::now();
    eprintln!("spectrolith: reading {} → {}", configuration.shared_memory.display(), configuration.out.display());
    loop {
        let index = match tick.step(started.elapsed()) {
            Step::Sleep(at) => {
                std::thread::sleep(at.saturating_sub(started.elapsed()));
                continue;
            }
            Step::Run { index, dropped } => {
                drops += dropped;
                index
            }
        };
        if configuration.seconds > 0.0 && started.elapsed().as_secs_f64() > configuration.seconds {
            break;
        }
        let start = Instant::now();
        let lag = start.duration_since(started).saturating_sub(tick.at(index)).as_micros() as u64;
        lag_maximum = lag_maximum.max(lag);
        // the list of flows, every 2 s
        if last_scan.is_none_or(|time| time.elapsed() > Duration::from_secs(2)) {
            last_scan = Some(Instant::now());
            let had: Vec<PathBuf> = tracks.iter().map(|track| track.flow.directory.clone()).collect();
            if meterable(&configuration.shared_memory, &had) != had {
                tracks = rebuild(&configuration.shared_memory, std::mem::take(&mut tracks));
                let channel_count: usize = tracks.iter().map(|track| track.flow.channels).sum();
                let spectrum_count = configuration.spectra.min(tracks.len());
                generation += 1;
                if channel_count == 0 {
                    backend = None;
                    out = None;
                } else {
                    let new_backend = Backend::new(channel_count, spectrum_count, configuration.cpu);
                    match out::Out::create(&configuration.out, &tracks.iter().map(|track| &track.flow).collect::<Vec<_>>(), spectrum_count, generation, RATE, &new_backend.name(), new_backend.is_gpu()) {
                        Ok(created) => out = Some(created),
                        Err(error) => eprintln!("spectrolith: {}: {error}", configuration.out.display()),
                    }
                    eprintln!("spectrolith: {} flows, {channel_count} channels, {spectrum_count} spectra, {} (generation {generation})", tracks.len(), new_backend.name());
                    meters = vec![0.0; METER * channel_count];
                    magnitudes = vec![0.0; spectrum_count * BINS];
                    records = vec![0.0; tracks.len() * RECORD];
                    spectra = vec![0.0; spectrum_count * BINS];
                    backend = Some(new_backend);
                }
            }
        }
        let (Some(running_backend), Some(writer)) = (backend.as_mut(), out.as_mut()) else { continue };
        let spectrum_count = spectra.len() / BINS;
        // one upload: every flow's new samples, then the spectrum windows
        running_backend.run(
            |sink| {
                for track in tracks.iter_mut() {
                    let (frames, skipped_now) = track.flow.fill(sink, track.first);
                    track.frames = frames;
                    skipped += skipped_now as u64;
                }
                for (spectrum_index, track) in tracks.iter().take(spectrum_count).enumerate() {
                    track.flow.window(sink, spectrum_index, &mut mono);
                }
            },
            &mut meters,
            &mut magnitudes,
        );
        for (track_index, track) in tracks.iter_mut().enumerate() {
            let (mut energy, mut peak, mut true_peak) = (0f64, 0f32, 0f32);
            for (channel, weight) in track.weights.iter().enumerate() {
                let meter = &meters[METER * (track.first + channel)..METER * (track.first + channel + 1)];
                energy += *weight as f64 * meter[0] as f64;
                peak = peak.max(meter[1]);
                true_peak = true_peak.max(meter[2]);
            }
            track.loud.feed(energy, track.frames);
            // the integrated loudness of each flow every 10th grain (200 milliseconds), the flows spread over the grains
            if (index + track_index as u64).is_multiple_of(10) {
                track.integrated = track.loud.integrated().map(|value| value as f32).unwrap_or(NONE);
            }
            let level = |value: Option<f64>| value.filter(|number| number.is_finite()).map(|number| number as f32).unwrap_or(NONE);
            let record = &mut records[track_index * RECORD..(track_index + 1) * RECORD];
            record[0] = level(track.loud.momentary());
            record[1] = level(track.loud.short_term());
            record[2] = track.integrated;
            record[3] = if peak > 0.0 { 20.0 * peak.log10() } else { NONE };
            record[4] = if track.frames > 0 { (energy / track.frames as f64) as f32 } else { 0.0 };
            record[5] = track.frames as f32;
            record[6] = track.flow.channels as f32;
            // the true peak, 4x oversampled (BS.1770-4 Annex 2, XTM (Ward-Beck XTM console) issue 116)
            record[7] = if true_peak > 0.0 { 20.0 * true_peak.log10() } else { NONE };
        }
        // a full-scale sine reads 1.0 in its bin (Hann: N/4)
        for (amplitude, magnitude) in spectra.iter_mut().zip(&magnitudes) {
            *amplitude = magnitude * (4.0 / FRAME as f32);
        }
        writer.write(index, tai_nanoseconds(), &records, &spectra);
        grains += 1;
        if let Some((every, milliseconds)) = configuration.stall {
            if every > 0 && grains % every == 0 {
                std::thread::sleep(Duration::from_millis(milliseconds));
            }
        }
        let busy = start.elapsed().as_nanos() as u64;
        if busy > GRAIN.as_nanos() as u64 {
            late += 1;
        }
        busy_maximum = busy_maximum.max(busy);
        busy_sum += busy;
        histogram[((busy / 100_000) as usize).min(2000)] += 1;
        writer.set(format::HEADER_GRAINS, grains);
        writer.set(format::HEADER_DROPS, drops);
        writer.set(format::HEADER_LATE, late);
        writer.set(format::HEADER_BUSY_LAST, busy);
        writer.set(format::HEADER_BUSY_MAXIMUM, busy_maximum);
        writer.set(format::HEADER_BUSY_SUM, busy_sum);
        writer.set(format::HEADER_LAG_MAXIMUM, lag_maximum);
        writer.set(format::HEADER_SKIPPED, skipped);
        writer.set(format::HEADER_TAI, tai_nanoseconds());
        if last_report.elapsed() > REPORT_EVERY {
            let total: u32 = histogram.iter().sum();
            let percentile = |fraction: f64| {
                let mut accumulated = 0;
                for (index, count) in histogram.iter().enumerate() {
                    accumulated += count;
                    if accumulated as f64 >= fraction * total as f64 {
                        return index as f64 / 10.0;
                    }
                }
                200.0
            };
            eprintln!(
                "spectrolith: {grains} grains, {drops} dropped, {late} late, work p50 {:.1} ms p99 {:.1} ms max {:.1} ms, lag max {:.1} ms, {} flows, {} → {}",
                percentile(0.5),
                percentile(0.99),
                busy_maximum as f64 / 1e6,
                lag_maximum as f64 / 1000.0,
                tracks.len(),
                running_backend.name(),
                writer.directory().display()
            );
            histogram.iter_mut().for_each(|count| *count = 0);
            last_report = Instant::now();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Writes a ring of one channel at `rate`: the 64 bytes of the header, and the samples.
    fn ring(base: &Path, id: &str, rate: u32) -> PathBuf {
        let directory = base.join("domain").join(id);
        std::fs::create_dir_all(&directory).unwrap();
        let mut header = vec![0u8; 64];
        header[0..4].copy_from_slice(&0x4D58_4C31u32.to_le_bytes());
        header[44..48].copy_from_slice(&rate.to_le_bytes());
        header[48..52].copy_from_slice(&1u32.to_le_bytes());
        header[52..56].copy_from_slice(&9600u32.to_le_bytes());
        std::fs::write(directory.join("ring.header"), header).unwrap();
        std::fs::write(directory.join("ring.data"), vec![0u8; 9600 * 4]).unwrap();
        directory
    }

    #[test]
    fn a_refused_ring_does_not_change_the_list() {
        let base = std::env::temp_dir().join(format!("wbs-spectrolith-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let house = ring(&base, "house", RATE);
        ring(&base, "compact-disc", 44_100);
        assert_eq!(meterable(&base, &[]), vec![house.clone()]);
        let tracks = rebuild(&base, Vec::new());
        let had: Vec<PathBuf> = tracks.iter().map(|track| track.flow.directory.clone()).collect();
        assert_eq!(meterable(&base, &had), had, "the next scan sees no change");
        let second = ring(&base, "second", RATE);
        assert_eq!(meterable(&base, &had), vec![house, second], "a new flow is a change");
        std::fs::remove_dir_all(&base).unwrap();
    }
}
