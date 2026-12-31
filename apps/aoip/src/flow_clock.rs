// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The sample slips and the sample-rate drift of each flow of this node, in one place (XTM.WBSps.ca#280).
//!
//! Both come from the ring header of each flow of the home MXL (Media eXchange Layer) domain, which every writer of
//! the Tap keeps, in this process or another:
//!
//! - slips: the overruns and underruns that the header counts. Each is a gap or a jump in the audio.
//! - drift: how fast the write head moves against the media clock on TAI (International Atomic Time), in parts per
//!   million. It is the slope of the head's offset from that clock over the last minutes, so it shows a writer that
//!   runs on its own crystal. A writer that follows the clock shows none. A network receiver drops and repeats samples
//!   once it is 10 milliseconds from the clock, and then reads near zero: its sender's own rate is not measured here.
//!   No number is given while the two halves of the window disagree (a step or a wander of the writer is no drift).
//!
//! Used by: GET /api/aoip/clock. lib.rs runs follow() in its own thread, so the drift builds up with no page open, in
//! each profile and with each PTP (Precision Time Protocol) source.

use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::io::Read;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The time between two looks at the headers. Why: sample() has several callers.
const SAMPLE_EVERY: Duration = Duration::from_secs(1);
/// A flow whose head did not move for this long is not being written.
const WRITTEN_WITHIN_NANOSECONDS: u64 = 10_000_000_000;
/// The samples of the offset that are kept: ten minutes.
const SAMPLES_KEPT: usize = 600;
/// The shortest span of samples that gives a drift.
///
/// Why: a writer wakes a few milliseconds early or late. Over 2 minutes that is some parts per million; over less, the
/// number would be noise.
const SHORTEST_WINDOW_SECONDS: f64 = 120.0;
/// A change of the offset between two samples that is larger than this is a jump of the writer, not drift.
const JUMP_SECONDS: f64 = 0.020;
/// The most that the drift of each half of the window may differ from the drift of the whole window, in parts per
/// million.
///
/// Why: a step of a few milliseconds, under JUMP_SECONDS, fits a line with over 100 parts per million. One half then
/// shows no such slope.
const HALVES_AGREE_PARTS_PER_MILLION: f64 = 5.0;
/// The most flows that are listed.
const FLOWS_LISTED: usize = 256;

/// What one look at a ring header tells.
#[derive(Clone, Copy, Debug)]
struct Look {
    written_nanoseconds: u64,
    /// The write head's place less the media clock's place at the time of that write, in seconds.
    offset_seconds: f64,
    sample_rate: u32,
    overruns: u32,
    underruns: u32,
}

/// Reads one header. None for a ring that was never written.
fn look(header: &wbs_mxl::RingHeader) -> Option<Look> {
    let (rate, length) = (header.sample_rate, header.buffer_length as usize);
    if header.magic != wbs_mxl::HEADER_MAGIC || rate == 0 || length == 0 || header.write_sequence == 0 {
        return None;
    }
    let clock = wbs_mxl::clock_position(header.tai_timestamp_nanoseconds, rate, length) as i64;
    // the ring goes round: the shorter way is the offset
    let ahead = (header.write_head as i64 - clock).rem_euclid(length as i64);
    let offset = if ahead > length as i64 / 2 { ahead - length as i64 } else { ahead };
    Some(Look {
        written_nanoseconds: header.tai_timestamp_nanoseconds,
        offset_seconds: offset as f64 / rate as f64,
        sample_rate: rate,
        overruns: header.overrun_count,
        underruns: header.underrun_count,
    })
}

/// What is kept of one flow.
#[derive(Default)]
struct Followed {
    label: String,
    last: Option<Look>,
    /// (TAI time of the write in seconds, offset in seconds), oldest first, with no jump between them.
    offsets: VecDeque<(f64, f64)>,
}

impl Followed {
    /// Takes one look. A slip, a jump or a new rate starts the drift again.
    fn take(&mut self, look: Look) {
        let restart = self.last.is_some_and(|last| {
            (last.overruns, last.underruns, last.sample_rate) != (look.overruns, look.underruns, look.sample_rate) || (look.offset_seconds - last.offset_seconds).abs() > JUMP_SECONDS
        });
        if restart {
            self.offsets.clear();
        }
        if self.last.is_none_or(|last| last.written_nanoseconds != look.written_nanoseconds) {
            self.offsets.push_back((look.written_nanoseconds as f64 / 1e9, look.offset_seconds));
            while self.offsets.len() > SAMPLES_KEPT {
                self.offsets.pop_front();
            }
        }
        self.last = Some(look);
    }

    /// Gives the seconds that the kept samples span.
    fn window_seconds(&self) -> f64 {
        match (self.offsets.front(), self.offsets.back()) {
            (Some(first), Some(last)) => last.0 - first.0,
            _ => 0.0,
        }
    }

    /// Gives the drift in parts per million (positive: the writer is fast), by the least squares line through the
    /// samples. None until they span SHORTEST_WINDOW_SECONDS, and while the line of either half of them differs by
    /// more than HALVES_AGREE_PARTS_PER_MILLION.
    fn drift_parts_per_million(&self) -> Option<f64> {
        if self.window_seconds() < SHORTEST_WINDOW_SECONDS {
            return None;
        }
        let middle = self.offsets.len() / 2;
        let whole = slope_parts_per_million(self.offsets.iter())?;
        let agrees = |half: Option<f64>| half.is_some_and(|half| (half - whole).abs() <= HALVES_AGREE_PARTS_PER_MILLION);
        (agrees(slope_parts_per_million(self.offsets.iter().take(middle))) && agrees(slope_parts_per_million(self.offsets.iter().skip(middle)))).then(|| (whole * 10.0).round() / 10.0)
    }
}

/// Gives the slope of the least squares line through (time, offset) samples, in parts per million. None for fewer
/// than two times.
fn slope_parts_per_million<'a>(samples: impl Iterator<Item = &'a (f64, f64)> + Clone) -> Option<f64> {
    let start = samples.clone().next()?.0;
    let count = samples.clone().count() as f64;
    let mean_time = samples.clone().map(|(time, _)| time - start).sum::<f64>() / count;
    let mean_offset = samples.clone().map(|(_, offset)| offset).sum::<f64>() / count;
    let (above, below) = samples.fold((0.0, 0.0), |(above, below), (time, offset)| {
        let from_mean = time - start - mean_time;
        (above + from_mean * (offset - mean_offset), below + from_mean * from_mean)
    });
    (below > 0.0).then(|| above / below * 1e6)
}

/// The flows that are followed, by flow id.
#[derive(Default)]
struct Flows {
    followed: HashMap<String, Followed>,
    sampled: Option<Instant>,
}

impl Flows {
    /// Looks at the header of each flow folder of `domain`. A folder that is gone is forgotten.
    fn read(&mut self, domain: &Path) {
        let mut present = HashMap::new();
        for entry in std::fs::read_dir(domain).into_iter().flatten().flatten() {
            let Ok(identifier) = entry.file_name().into_string() else { continue };
            let mut bytes = [0u8; wbs_mxl::HEADER_SIZE];
            // a plain read: it marks no reader, so an idle module stays idle
            if std::fs::File::open(entry.path().join("ring.header")).and_then(|mut file| file.read_exact(&mut bytes)).is_err() {
                continue;
            }
            let Some(look) = look(&wbs_mxl::unpack_header(&bytes)) else { continue };
            let mut followed = self.followed.remove(&identifier).unwrap_or_else(|| Followed { label: label_of(&entry.path()), ..Followed::default() });
            followed.take(look);
            present.insert(identifier, followed);
        }
        self.followed = present;
    }

    /// Gives the flows that are written now, and those that slipped, sorted by flow id.
    fn rows(&self, now_nanoseconds: u64) -> Vec<Value> {
        let mut rows: Vec<(&String, Value)> = self
            .followed
            .iter()
            .filter_map(|(identifier, followed)| {
                let look = followed.last?;
                let written = now_nanoseconds.saturating_sub(look.written_nanoseconds) <= WRITTEN_WITHIN_NANOSECONDS;
                let slips = u64::from(look.overruns) + u64::from(look.underruns);
                (written || slips > 0).then(|| {
                    (identifier, json!({
                        "id": identifier, "label": followed.label, "sample_rate": look.sample_rate, "written": written,
                        "slips": slips, "overruns": look.overruns, "underruns": look.underruns,
                        "drift_parts_per_million": followed.drift_parts_per_million().filter(|_| written),
                        "window_seconds": followed.window_seconds().round(),
                    }))
                })
            })
            .collect();
        rows.sort_by(|first, second| first.0.cmp(second.0));
        rows.into_iter().map(|(_, row)| row).take(FLOWS_LISTED).collect()
    }
}

/// Gives the label of the flow in `folder`, from its flow_def.json.
fn label_of(folder: &Path) -> String {
    std::fs::read(folder.join("flow_def.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .and_then(|definition| definition["label"].as_str().map(str::to_string))
        .unwrap_or_default()
}

/// The flow memory of this process.
static FLOWS: Mutex<Option<Flows>> = Mutex::new(None);

/// Looks at the headers once each second, and gives the rows of GET /api/aoip/clock.
pub(crate) fn sample() -> Vec<Value> {
    let mut held = FLOWS.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let flows = held.get_or_insert_with(Flows::default);
    let now = Instant::now();
    if flows.sampled.is_none_or(|at| now.saturating_duration_since(at) >= SAMPLE_EVERY) {
        flows.sampled = Some(now);
        let home = wbs_mxl::engine();
        flows.read(&Path::new(&home.shared_memory_base_folder()).join(home.domain_id()));
    }
    flows.rows(wbs_common::current_tai_nanoseconds())
}

/// Looks at the headers once each second until `stop`.
///
/// Why: the drift needs minutes of samples; they must not depend on a request or on the PTP source.
pub(crate) fn follow(stop: &AtomicBool) {
    while !wbs_sys::wait_or_stopped(stop, SAMPLE_EVERY.as_secs_f64()) {
        sample();
    }
}

/// The unit tests of the slips and the drift.
#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;
    const LENGTH: u32 = 480_000;

    /// Gives the header of a flow written at `second`, whose head is `offset_samples` from the media clock.
    fn header(second: u64, offset_samples: i64, underruns: u32) -> [u8; wbs_mxl::HEADER_SIZE] {
        let written = (1_000_000 + second) * 1_000_000_000;
        let head = (wbs_mxl::clock_position(written, RATE, LENGTH as usize) as i64 + offset_samples).rem_euclid(LENGTH as i64);
        wbs_mxl::pack_header(head as u32, second + 1, written, 0, underruns, 256, RATE, 2, LENGTH)
    }

    fn take(followed: &mut Followed, second: u64, offset_samples: i64, underruns: u32) {
        followed.take(look(&wbs_mxl::unpack_header(&header(second, offset_samples, underruns))).unwrap());
    }

    #[test]
    fn a_writer_on_its_own_crystal_shows_its_drift_after_the_window() {
        let mut followed = Followed::default();
        // 100 parts per million fast is 4.8 samples each second
        for second in 0..SHORTEST_WINDOW_SECONDS as u64 {
            take(&mut followed, second, (second as i64 * 24) / 5, 0);
        }
        assert_eq!(followed.drift_parts_per_million(), None, "the window is too short");
        for second in SHORTEST_WINDOW_SECONDS as u64..300 {
            take(&mut followed, second, (second as i64 * 24) / 5, 0);
        }
        assert_eq!(followed.drift_parts_per_million(), Some(100.0));
    }

    #[test]
    fn a_writer_on_the_clock_has_no_drift_across_the_ring_end() {
        let mut followed = Followed::default();
        // the ring is 10 seconds: the clock goes round it 30 times here
        for second in 0..300 {
            take(&mut followed, second, -256, 0);
        }
        assert_eq!(followed.drift_parts_per_million(), Some(0.0));
    }

    #[test]
    fn a_slip_or_a_jump_starts_the_drift_again() {
        let mut followed = Followed::default();
        for second in 0..200 {
            take(&mut followed, second, 0, 0);
        }
        take(&mut followed, 200, 0, 1);
        assert_eq!((followed.window_seconds(), followed.drift_parts_per_million()), (0.0, None));
        take(&mut followed, 201, 0, 1);
        take(&mut followed, 202, 2400, 1);
        assert_eq!(followed.window_seconds(), 0.0);
    }

    #[test]
    fn a_step_under_the_jump_limit_is_not_read_as_drift() {
        // (samples of the step, the second of the step, the seconds of the window): 15 and 5 milliseconds
        for (step, at, seconds) in [(720, 75, 150), (-720, 75, 150), (240, 60, 121), (720, 30, 150), (720, 120, 150)] {
            let mut followed = Followed::default();
            for second in 0..seconds {
                take(&mut followed, second, if second < at { 0 } else { step }, 0);
            }
            assert_eq!(followed.drift_parts_per_million(), None, "a step of {step} samples at {at} of {seconds} seconds");
        }
    }

    #[test]
    fn each_flow_of_the_domain_is_listed_with_its_slips() {
        let domain = std::env::temp_dir().join(format!("wbs-flow-clock-{}", std::process::id()));
        for (identifier, second, underruns) in [("writing", 100, 0), ("stopped", 0, 0), ("slipped", 0, 3)] {
            let folder = domain.join(identifier);
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("ring.header"), header(second, 0, underruns)).unwrap();
            std::fs::write(folder.join("flow_def.json"), json!({"label": identifier.to_uppercase()}).to_string()).unwrap();
        }
        let mut flows = Flows::default();
        flows.read(&domain);
        let rows = flows.rows(1_000_101 * 1_000_000_000);
        let listed: Vec<(&str, &str, u64, bool)> = rows.iter().map(|row| (row["id"].as_str().unwrap(), row["label"].as_str().unwrap(), row["slips"].as_u64().unwrap(), row["written"] == true)).collect();
        assert_eq!(listed, [("slipped", "SLIPPED", 3, false), ("writing", "WRITING", 0, true)]);
        std::fs::remove_dir_all(&domain).unwrap();
        flows.read(&domain);
        assert!(flows.rows(0).is_empty(), "a flow that is gone is forgotten");
    }
}
