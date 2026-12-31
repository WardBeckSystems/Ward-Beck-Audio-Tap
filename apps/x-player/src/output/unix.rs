// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The playout thread and the writers (output.rs says what it does).

use super::*;
use crate::channel::Frame;
use crate::player::{cue, player, DECK};
use crate::timeline::{VideoFormat, SAMPLE_RATE};
use serde_json::json;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use wbs_mxl::{current_tai_nanoseconds, engine, MxlFlow};

/// The history that the player's MXL (Media eXchange Layer) domain keeps, nanoseconds: half a second.
const HISTORY_NANOSECONDS: u64 = 500_000_000;
/// A playout that is more than this many frames behind goes on from the present frame.
const MOST_FRAMES_BEHIND: u64 = 5;
/// The length of the ring of each engine flow, seconds.
const ENGINE_RING_SECONDS: usize = 2;

/// The writers of one output.
struct Writers {
    format: VideoFormat,
    picture: mxl::GrainWriter,
    sound: mxl::SamplesWriter,
    engine: Arc<MxlFlow>,
    /// The sound of the frame that runs now, written when it has passed: (frame, interleaved stereo).
    pending: Option<(u64, Vec<f32>)>,
}

/// Loads libmxl: WBS_MXL_SO, else the build of MXL-SDK, the folder of the Tap, /opt/mxl/lib, the system's search.
fn load_library() -> Result<mxl::MxlInstance, String> {
    let name = format!("{}mxl{}", std::env::consts::DLL_PREFIX, std::env::consts::DLL_SUFFIX);
    let mut candidates = Vec::new();
    match std::env::var("WBS_MXL_SO") {
        Ok(path) if !path.is_empty() => candidates.push(PathBuf::from(path)),
        _ => {
            candidates.push(mxl::config::get_mxl_so_path());
            if let Some(folder) = std::env::current_exe().ok().and_then(|executable| executable.parent().map(PathBuf::from)) {
                candidates.extend([folder.join(&name), folder.join("lib").join(&name)]);
            }
            candidates.extend([PathBuf::from("/opt/mxl/lib").join(&name), PathBuf::from(&name)]);
        }
    }
    let api = candidates.iter().find_map(|path| mxl::load_api(path).ok()).ok_or("NO MXL SDK (libmxl)")?;
    let domain = PathBuf::from(wbs_common::shared_memory_base()).join(DOMAIN_FOLDER);
    std::fs::create_dir_all(&domain).map_err(|error| error.to_string())?;
    let options = domain.join("options.json");
    if !options.exists() {
        std::fs::write(&options, json!({"urn:x-mxl:option:history_duration/v1.0": HISTORY_NANOSECONDS}).to_string()).map_err(|error| error.to_string())?;
    }
    mxl::MxlInstance::new(api, &domain.to_string_lossy(), "").map_err(|error| error.to_string())
}

/// The flow definition of a picture flow.
fn picture_definition(channel: usize, format: VideoFormat) -> serde_json::Value {
    let component = |name: &str, width: usize| json!({"name": name, "width": width, "height": format.height, "bit_depth": 10});
    json!({
        "id": PICTURE_FLOWS[channel],
        "description": LABELS[channel],
        "label": LABELS[channel],
        "tags": {"urn:x-nmos:tag:grouphint/v1.0": [format!("{}:Video", LABELS[channel])]},
        "format": "urn:x-nmos:format:video",
        "parents": [],
        "media_type": "video/v210",
        "grain_rate": {"numerator": format.rate_numerator, "denominator": format.rate_denominator},
        "frame_width": format.width,
        "frame_height": format.height,
        "interlace_mode": "progressive",
        "colorspace": "BT709",
        "components": [component("Y", format.width), component("Cb", format.width / 2), component("Cr", format.width / 2)],
    })
}

/// The flow definition of a sound flow.
fn sound_definition(channel: usize) -> serde_json::Value {
    json!({
        "id": SOUND_FLOWS[channel],
        "description": LABELS[channel],
        "label": LABELS[channel],
        "tags": {"urn:x-nmos:tag:grouphint/v1.0": [format!("{}:Audio", LABELS[channel])]},
        "format": "urn:x-nmos:format:audio",
        "parents": [],
        "media_type": "audio/float32",
        "sample_rate": {"numerator": SAMPLE_RATE, "denominator": 1},
        "channel_count": 2,
        "bit_depth": 32,
    })
}

impl Writers {
    fn open(instance: &mxl::MxlInstance, channel: usize, format: VideoFormat) -> Result<Writers, String> {
        let text = |error: mxl::Error| error.to_string();
        let domain = PathBuf::from(wbs_common::shared_memory_base()).join(DOMAIN_FOLDER);
        // a flow left by an earlier run or format keeps its old raster: these identifiers are the player's own
        for flow in [PICTURE_FLOWS[channel], SOUND_FLOWS[channel]] {
            let _ = std::fs::remove_dir_all(domain.join(format!("{flow}.mxl-flow")));
        }
        let (writer, _, _) = instance.create_flow_writer(&picture_definition(channel, format).to_string(), None).map_err(text)?;
        let picture = writer.to_grain_writer().map_err(text)?;
        let (writer, _, _) = instance.create_flow_writer(&sound_definition(channel).to_string(), None).map_err(text)?;
        let sound = writer.to_samples_writer().map_err(text)?;
        let mxl_engine = engine();
        let engine_flow = Arc::new(MxlFlow::new(&mxl_engine.shared_memory_base_folder(), &mxl_engine.domain_id(), &engine_flow(channel), LABELS[channel], SAMPLE_RATE as u32, 2, SAMPLE_RATE as usize * ENGINE_RING_SECONDS, 256, "generator"));
        engine_flow.ensure_open();
        wbs_mxl::register_flow(engine_flow.clone());
        Ok(Writers { format, picture, sound, engine: engine_flow, pending: None })
    }

    /// Writes the picture of frame `index`, and the sound of the frame before it. `clock_samples` is how far the MXL
    /// clock is ahead of the engine's sample count.
    fn write(&mut self, index: u64, frame: Frame, clock_samples: i64) -> Result<(), String> {
        let text = |error: mxl::Error| error.to_string();
        let mut grain = self.picture.open_grain(index).map_err(text)?;
        let payload = grain.payload_mut();
        let length = payload.len().min(frame.picture.len());
        payload[..length].copy_from_slice(&frame.picture[..length]);
        let slices = grain.total_slices();
        grain.commit(slices).map_err(text)?;
        let Some((before, sound)) = self.pending.replace((index, frame.sound)) else { return Ok(()) };
        let frames = sound.len() / 2;
        let channels: [Vec<f64>; 2] = std::array::from_fn(|side| sound.chunks_exact(2).map(|pair| f64::from(pair[side])).collect());
        let start = self.format.sample_of_frame(before);
        wbs_mxl::write_planar_at(&self.engine, start.saturating_add_signed(-clock_samples), &channels);
        let mut access = self.sound.open_samples(start + frames as u64, frames).map_err(text)?;
        for (side, samples) in channels.iter().enumerate() {
            let (first, second) = access.channel_data_mut(side).map_err(text)?;
            for (target, sample) in first.chunks_exact_mut(4).chain(second.chunks_exact_mut(4)).zip(samples) {
                target.copy_from_slice(&(*sample as f32).to_le_bytes());
            }
        }
        access.commit().map_err(text)
    }
}

/// Starts the playout thread; a second call does nothing.
pub fn start() {
    static STARTED: AtomicBool = AtomicBool::new(false);
    if STARTED.swap(true, Ordering::AcqRel) {
        return;
    }
    let spawned = std::thread::Builder::new().name("player-playout".into()).spawn(|| match load_library() {
        Ok(instance) => run(&instance),
        Err(error) => {
            wbs_log::warn("avplayer", &error);
            player().output_fault = error;
            // the next cue tries again
            STARTED.store(false, Ordering::Release);
        }
    });
    if let Err(error) = spawned {
        wbs_log::warn("avplayer", &format!("no playout thread: {error}"));
    }
}

/// Plays frame after frame on the frame boundaries of the MXL clock.
fn run(instance: &mxl::MxlInstance) {
    let mut writers: [Option<Writers>; 2] = [None, None];
    let mut last = 0;
    loop {
        let format = player().channels[DECK].format;
        let now = instance.get_time();
        let frame = format.frame_at(now);
        if frame <= last {
            let wait = format.nanoseconds_of_frame(last + 1).saturating_sub(now);
            std::thread::sleep(Duration::from_nanos(wait.clamp(200_000, 100_000_000)));
            continue;
        }
        if last == 0 || frame - last > MOST_FRAMES_BEHIND {
            last = frame - 1;
        }
        // whole seconds: the MXL clock is the system's TAI (International Atomic Time) clock, the engine's is UTC (Coordinated Universal Time) plus
        // a fixed offset, and they differ only where the system does not know that offset
        let clock_samples = ((now as i128 - i128::from(current_tai_nanoseconds()) + 500_000_000).div_euclid(1_000_000_000) as i64) * SAMPLE_RATE as i64;
        for index in last + 1..=frame {
            play_frame(instance, &mut writers, index, clock_samples);
        }
        last = frame;
    }
}

/// Plays frame `index` of each output that has been used.
fn play_frame(instance: &mxl::MxlInstance, writers: &mut [Option<Writers>; 2], index: u64, clock_samples: i64) {
    for (channel, writer) in writers.iter_mut().enumerate() {
        let (frame, format, used) = {
            let mut player = player();
            let slot = &player.slots[channel];
            let used = slot.cued.is_some() || slot.on_air.is_some() || slot.loading || player.channels[channel].cued.is_some() || player.channels[channel].on_air();
            if !used && writer.is_none() {
                continue;
            }
            let (frame, wanted) = player.tick(channel, index);
            if let Some(identifier) = wanted {
                if let Err(error) = cue(&mut player, identifier) {
                    player.slots[channel].fault = error;
                }
            }
            (frame, player.channels[channel].format, used)
        };
        if writer.as_ref().is_none_or(|writer| writer.format != format) {
            if !used {
                *writer = None;
                continue;
            }
            // the writers of the old format let go of their flows first
            *writer = None;
            match Writers::open(instance, channel, format) {
                Ok(opened) => *writer = Some(opened),
                Err(error) => {
                    player().output_fault = error;
                    continue;
                }
            }
        }
        let Some(writer) = writer.as_mut() else { continue };
        let outcome = writer.write(index, frame, clock_samples);
        let mut player = player();
        player.output_fault = outcome.err().unwrap_or_default();
    }
}
