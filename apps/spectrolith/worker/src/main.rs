// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! `ward-beck-spectrolith`: the spectrolith worker (GPU audit R.1, Tap #36).
//!
//! Every 20 ms grain it reads the new samples of every MXL flow ring (planar f32 in `/dev/shm/mxl`), puts them all
//! into one upload, and runs the BS.1770 meter of every channel and the spectrum of the first flows in one batch:
//! `wbs_gpu::gpu::GrainPlan` on the GPU, `wbs_gpu::cpu::Grain` when `Gpu::new()` gives None (or `--cpu`). It writes
//! the meter values (M, S, I, peak, true peak) of every flow and the spectra into the data ring `spectrolith.ring` (the layout is
//! apps/spectrolith/src/format.rs). A tick that passed while a late grain ran is dropped, not queued (tick.rs).
//!
//! The Tap's spectrolith plugin (apps/spectrolith, the install option `"spectrolith": true` / WBS_SPECTROLITH=1) runs
//! it as a child and serves the ring at /api/spectrolith.
//!
//! ```text
//! ward-beck-spectrolith [--shm DIR] [--out DIR] [--spectra N] [--cpu] [--secs S] [--stall EVERY:MS]
//! ward-beck-spectrolith synth --dir DIR [--flows 1000] [--channels 2] [--secs S]   the measurement's rings
//! ward-beck-spectrolith --probe                                                       which path would run
//! ```
//!
//! Defaults: `--shm` WBS_SPECTROLITH_SHM, else WBS_SHM_BASE, else /dev/shm/mxl; `--out` WBS_SPECTROLITH_OUT, else
//! `wbs-spectrolith` beside the shm folder; `--spectra` WBS_SPECTROLITH_SPECTRA, else 16 flows; `--cpu`
//! WBS_SPECTROLITH_CPU=1. `--stall` sleeps MS ms inside every EVERY-th grain (the late-grain test). Only 48 kHz flows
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

/// The path that runs the grains. Why: the GPU when there is one, else the CPU; the same calls for both.
enum Backend {
    #[cfg(feature = "gpu")]
    Gpu(wbs_gpu::gpu::GrainPlan<'static>),
    Cpu(wbs_gpu::cpu::Grain),
}

#[cfg(feature = "gpu")]
fn gpu() -> Option<&'static wbs_gpu::gpu::Gpu> {
    static G: std::sync::OnceLock<Option<wbs_gpu::gpu::Gpu>> = std::sync::OnceLock::new();
    G.get_or_init(wbs_gpu::gpu::Gpu::new).as_ref()
}

impl Backend {
    /// A backend for `c` meter channels and `s` spectra. Why: made again when the list of flows changes.
    fn new(c: usize, s: usize, cpu: bool) -> Backend {
        #[cfg(feature = "gpu")]
        if !cpu {
            if let Some(g) = gpu() {
                return Backend::Gpu(wbs_gpu::gpu::GrainPlan::new(g, c, s, RATE as f64));
            }
        }
        let _ = cpu;
        Backend::Cpu(wbs_gpu::cpu::Grain::new(c, s, RATE as f64))
    }

    fn is_gpu(&self) -> bool {
        !matches!(self, Backend::Cpu(_))
    }

    fn name(&self) -> String {
        match self {
            #[cfg(feature = "gpu")]
            Backend::Gpu(_) => gpu().map(|g| g.name.clone()).unwrap_or_default(),
            Backend::Cpu(_) => "CPU".into(),
        }
    }

    fn run(&mut self, fill: impl FnOnce(&mut dyn GrainSink), meters: &mut [f32], mags: &mut [f32]) {
        match self {
            #[cfg(feature = "gpu")]
            Backend::Gpu(p) => p.run(fill, meters, mags),
            Backend::Cpu(p) => p.run(fill, meters, mags),
        }
    }
}

/// One metered flow: its ring, its loudness, its channel weights, its first meter channel in the grain.
struct Track {
    flow: Flow,
    loud: Loud,
    w: Vec<f32>,
    first: usize,
    n: usize,
    integrated: f32,
}

/// The settings from the command line and the environment.
struct Cfg {
    shm: PathBuf,
    out: PathBuf,
    spectra: usize,
    cpu: bool,
    secs: f64,
    stall: Option<(u64, u64)>,
}

fn arg(args: &[String], k: &str) -> Option<String> {
    args.iter().position(|a| a == k).and_then(|i| args.get(i + 1).cloned())
}

fn env(k: &str) -> Option<String> {
    std::env::var(k).ok().filter(|v| !v.trim().is_empty())
}

fn cfg(args: &[String]) -> Cfg {
    let shm = PathBuf::from(arg(args, "--shm").or_else(|| env("WBS_SPECTROLITH_SHM")).or_else(|| env("WBS_SHM_BASE")).unwrap_or_else(|| "/dev/shm/mxl".into()));
    let out = arg(args, "--out").or_else(|| env("WBS_SPECTROLITH_OUT")).map(PathBuf::from).unwrap_or_else(|| shm.parent().unwrap_or(Path::new("/tmp")).join("wbs-spectrolith"));
    let spectra = arg(args, "--spectra").or_else(|| env("WBS_SPECTROLITH_SPECTRA")).and_then(|v| v.parse().ok()).unwrap_or(16);
    let cpu = args.iter().any(|a| a == "--cpu") || env("WBS_SPECTROLITH_CPU").is_some_and(|v| v == "1");
    let secs = arg(args, "--secs").and_then(|v| v.parse().ok()).unwrap_or(0.0);
    let stall = arg(args, "--stall").and_then(|v| {
        let (a, b) = v.split_once(':')?;
        Some((a.parse().ok()?, b.parse().ok()?))
    });
    Cfg { shm, out, spectra, cpu, secs, stall }
}

fn tai_ns() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0) + 37_000_000_000
}

/// Makes the tracks for the rings under `shm`, keeping the state of the ones already open. Why: a rescan must not
/// reset the loudness of the flows that stay.
fn rebuild(shm: &Path, old: Vec<Track>) -> Vec<Track> {
    let mut old: std::collections::HashMap<PathBuf, Track> = old.into_iter().map(|t| (t.flow.dir.clone(), t)).collect();
    let mut out = Vec::new();
    let mut first = 0;
    for (dir, domain, id) in rings::scan(shm) {
        let t = match old.remove(&dir) {
            Some(t) => Some(t),
            None => Flow::open(&dir, &domain, &id).filter(|f| f.rate == RATE).map(|flow| Track {
                loud: Loud::new(flow.rate),
                w: loud::weights(flow.channels),
                flow,
                first: 0,
                n: 0,
                integrated: NONE,
            }),
        };
        if let Some(mut t) = t {
            t.first = first;
            first += t.flow.channels;
            out.push(t);
        }
    }
    out
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("synth") {
        let dir = PathBuf::from(arg(&args, "--dir").expect("synth --dir DIR"));
        let flows = arg(&args, "--flows").and_then(|v| v.parse().ok()).unwrap_or(1000);
        let channels = arg(&args, "--channels").and_then(|v| v.parse().ok()).unwrap_or(2);
        let secs = arg(&args, "--secs").and_then(|v| v.parse().ok()).unwrap_or(0.0);
        if let Err(e) = rings::synth(&dir, flows, channels, secs) {
            eprintln!("synth: {e}");
            std::process::exit(1);
        }
        return;
    }
    let cfg = cfg(&args);
    if args.iter().any(|a| a == "--probe") {
        let b = Backend::new(1, 0, cfg.cpu);
        println!("{{\"gpu\":{},\"name\":\"{}\"}}", b.is_gpu(), b.name().replace('"', "'"));
        return;
    }
    run(cfg);
}

/// The grain loop. Why: see the file comment.
fn run(cfg: Cfg) {
    let t0 = Instant::now();
    let mut tick = Tick::new(GRAIN);
    let mut tracks: Vec<Track> = Vec::new();
    let mut backend: Option<Backend> = None;
    let mut out: Option<out::Out> = None;
    let (mut meters, mut mags, mut records, mut spectra) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let mut mono = Vec::with_capacity(FRAME);
    let (mut gen, mut last_scan) = (0u64, None::<Instant>);
    let (mut grains, mut drops, mut late, mut skipped) = (0u64, 0u64, 0u64, 0u64);
    let (mut busy_max, mut busy_sum, mut lag_max) = (0u64, 0u64, 0u64);
    // the work of each grain in 0.1 ms bins (the report's p50 / p99), since the last report
    let mut hist = vec![0u32; 2001];
    let mut last_report = Instant::now();
    eprintln!("spectrolith: reading {} → {}", cfg.shm.display(), cfg.out.display());
    loop {
        let index = match tick.step(t0.elapsed()) {
            Step::Sleep(at) => {
                std::thread::sleep(at.saturating_sub(t0.elapsed()));
                continue;
            }
            Step::Run { index, dropped } => {
                drops += dropped;
                index
            }
        };
        if cfg.secs > 0.0 && t0.elapsed().as_secs_f64() > cfg.secs {
            break;
        }
        let start = Instant::now();
        let lag = start.duration_since(t0).saturating_sub(tick.at(index)).as_micros() as u64;
        lag_max = lag_max.max(lag);
        // the list of flows, every 2 s
        if last_scan.is_none_or(|t| t.elapsed() > Duration::from_secs(2)) {
            last_scan = Some(Instant::now());
            let now: Vec<PathBuf> = rings::scan(&cfg.shm).into_iter().map(|(d, ..)| d).collect();
            let had: Vec<PathBuf> = tracks.iter().map(|t| t.flow.dir.clone()).collect();
            if now != had || backend.is_none() {
                tracks = rebuild(&cfg.shm, std::mem::take(&mut tracks));
                let c: usize = tracks.iter().map(|t| t.flow.channels).sum();
                let s = cfg.spectra.min(tracks.len());
                gen += 1;
                if c == 0 {
                    backend = None;
                    out = None;
                } else {
                    let b = Backend::new(c, s, cfg.cpu);
                    match out::Out::create(&cfg.out, &tracks.iter().map(|t| &t.flow).collect::<Vec<_>>(), s, gen, RATE, &b.name(), b.is_gpu()) {
                        Ok(o) => out = Some(o),
                        Err(e) => eprintln!("spectrolith: {}: {e}", cfg.out.display()),
                    }
                    eprintln!("spectrolith: {} flows, {c} channels, {s} spectra, {} (generation {gen})", tracks.len(), b.name());
                    meters = vec![0.0; METER * c];
                    mags = vec![0.0; s * BINS];
                    records = vec![0.0; tracks.len() * RECORD];
                    spectra = vec![0.0; s * BINS];
                    backend = Some(b);
                }
            }
        }
        let (Some(b), Some(o)) = (backend.as_mut(), out.as_mut()) else { continue };
        let s = spectra.len() / BINS;
        // one upload: every flow's new samples, then the spectrum windows
        b.run(
            |sink| {
                for t in tracks.iter_mut() {
                    let (n, sk) = t.flow.fill(sink, t.first);
                    t.n = n;
                    skipped += sk as u64;
                }
                for (j, t) in tracks.iter().take(s).enumerate() {
                    t.flow.window(sink, j, &mut mono);
                }
            },
            &mut meters,
            &mut mags,
        );
        for (i, t) in tracks.iter_mut().enumerate() {
            let (mut e, mut peak, mut tp) = (0f64, 0f32, 0f32);
            for (ch, w) in t.w.iter().enumerate() {
                let m = &meters[METER * (t.first + ch)..METER * (t.first + ch + 1)];
                e += *w as f64 * m[0] as f64;
                peak = peak.max(m[1]);
                tp = tp.max(m[2]);
            }
            t.loud.feed(e, t.n);
            // the integrated loudness of each flow every 10th grain (200 ms), the flows spread over the grains
            if (index + i as u64).is_multiple_of(10) {
                t.integrated = t.loud.integrated().map(|v| v as f32).unwrap_or(NONE);
            }
            let l = |v: Option<f64>| v.filter(|x| x.is_finite()).map(|x| x as f32).unwrap_or(NONE);
            let r = &mut records[i * RECORD..(i + 1) * RECORD];
            r[0] = l(t.loud.momentary());
            r[1] = l(t.loud.short_term());
            r[2] = t.integrated;
            r[3] = if peak > 0.0 { 20.0 * peak.log10() } else { NONE };
            r[4] = if t.n > 0 { (e / t.n as f64) as f32 } else { 0.0 };
            r[5] = t.n as f32;
            r[6] = t.flow.channels as f32;
            // the true peak, 4x oversampled (BS.1770-4 Annex 2, XTM#116)
            r[7] = if tp > 0.0 { 20.0 * tp.log10() } else { NONE };
        }
        // a full-scale sine reads 1.0 in its bin (Hann: N/4)
        for (a, m) in spectra.iter_mut().zip(&mags) {
            *a = m * (4.0 / FRAME as f32);
        }
        o.write(index, tai_ns(), &records, &spectra);
        grains += 1;
        if let Some((every, ms)) = cfg.stall {
            if every > 0 && grains % every == 0 {
                std::thread::sleep(Duration::from_millis(ms));
            }
        }
        let busy = start.elapsed().as_nanos() as u64;
        if busy > GRAIN.as_nanos() as u64 {
            late += 1;
        }
        busy_max = busy_max.max(busy);
        busy_sum += busy;
        hist[((busy / 100_000) as usize).min(2000)] += 1;
        o.set(format::H_GRAINS, grains);
        o.set(format::H_DROPS, drops);
        o.set(format::H_LATE, late);
        o.set(format::H_BUSY_LAST, busy);
        o.set(format::H_BUSY_MAX, busy_max);
        o.set(format::H_BUSY_SUM, busy_sum);
        o.set(format::H_LAG_MAX, lag_max);
        o.set(format::H_SKIPPED, skipped);
        o.set(format::H_TAI, tai_ns());
        if last_report.elapsed() > Duration::from_secs(10) {
            let total: u32 = hist.iter().sum();
            let pct = |p: f64| {
                let mut acc = 0;
                for (i, c) in hist.iter().enumerate() {
                    acc += c;
                    if acc as f64 >= p * total as f64 {
                        return i as f64 / 10.0;
                    }
                }
                200.0
            };
            eprintln!(
                "spectrolith: {grains} grains, {drops} dropped, {late} late, work p50 {:.1} ms p99 {:.1} ms max {:.1} ms, lag max {:.1} ms, {} flows, {} → {}",
                pct(0.5),
                pct(0.99),
                busy_max as f64 / 1e6,
                lag_max as f64 / 1000.0,
                tracks.len(),
                b.name(),
                o.dir().display()
            );
            hist.iter_mut().for_each(|c| *c = 0);
            last_report = Instant::now();
        }
    }
}
