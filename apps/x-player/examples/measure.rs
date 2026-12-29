// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Measures picture against sound from the written flows of the player's deck: the test files show a white picture and
//! start a click at the same moment.
//!
//! `cargo run --release -p wbs-x-player --example measure -- <MXL root> <seconds> [loop]` (WBS_MXL_SO names libmxl;
//! `loop` measures the loop player's flows)
//!
//! It reads each picture grain and each sound sample of the MXL (Media eXchange Layer) flows as they are written, and
//! prints every white picture, every click, and how many samples each click is from the start of its picture. It also
//! reads the output's engine flow (`wbs-avplayer-1` or `-2`) at the same samples.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const SOUND_BLOCK: u64 = 480;
/// A sample above this is part of a click.
const CLICK_LEVEL: f32 = 0.02;

/// The ring file of the engine flow of `output`.
fn engine_ring(root: &Path, output: usize) -> Option<PathBuf> {
    let flow = format!("wbs-avplayer-{}", output + 1);
    std::fs::read_dir(root).ok()?.flatten().map(|entry| entry.path().join(&flow).join("ring.data")).find(|path| path.is_file())
}

fn main() {
    let mut arguments = std::env::args().skip(1);
    let root = PathBuf::from(arguments.next().expect("the MXL root"));
    let seconds: u64 = arguments.next().and_then(|text| text.parse().ok()).unwrap_or(10);
    let output = usize::from(arguments.next().is_some_and(|word| word == "loop"));
    let domain = root.join(wbs_x_player::DOMAIN_FOLDER);
    let library = std::env::var("WBS_MXL_SO").expect("WBS_MXL_SO");
    let api = mxl::load_api(&library).expect("libmxl");
    let instance = mxl::MxlInstance::new(api, &domain.to_string_lossy(), "").expect("instance");
    let definition: serde_json::Value = serde_json::from_str(&instance.get_flow_def(wbs_x_player::PICTURE_FLOWS[output]).expect("picture flow")).expect("definition");
    let (numerator, denominator) = (definition["grain_rate"]["numerator"].as_u64().expect("rate"), definition["grain_rate"]["denominator"].as_u64().unwrap_or(1));
    let width = definition["frame_width"].as_u64().expect("width") as usize;
    let height = definition["frame_height"].as_u64().expect("height") as usize;
    let line = width.div_ceil(48) * 128;
    let sample_of_frame = |frame: u64| ((u128::from(frame) * 48_000 * u128::from(denominator) + u128::from(numerator) / 2) / u128::from(numerator)) as u64;
    let pictures = instance.create_flow_reader(wbs_x_player::PICTURE_FLOWS[output]).expect("reader").to_grain_reader().expect("grains");
    let sounds = instance.create_flow_reader(wbs_x_player::SOUND_FLOWS[output]).expect("reader").to_samples_reader().expect("samples");
    let ring = engine_ring(&root, output);
    let clock_samples = {
        let now = instance.get_time() as i128;
        let coordinated = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).expect("clock").as_nanos() as i128 + 37_000_000_000;
        ((now - coordinated + 500_000_000).div_euclid(1_000_000_000) as i64) * 48_000
    };
    let mut frame = pictures.get_runtime_info().expect("head").headIndex;
    let mut sample = sound_start(&sounds, sample_of_frame(frame));
    let (mut flashes, mut clicks, mut missing, mut black) = (Vec::new(), Vec::<(u64, f32)>::new(), 0, 0);
    let mut engine_checks = Vec::new();
    let mut checked = 0;
    let mut last_loud = 0;
    let mut peak = 0.0f32;
    let asked = Instant::now();
    while asked.elapsed() < Duration::from_secs(seconds) {
        match pictures.get_complete_grain(frame, Duration::from_millis(100)) {
            Ok(grain) if grain.index == frame => {
                let at = height / 2 * line + line / 2 / 16 * 16;
                let luma = (u32::from_le_bytes(grain.payload[at..at + 4].try_into().expect("word")) >> 10) & 1023;
                if luma > 500 {
                    flashes.push(frame);
                } else if luma < 100 {
                    black += 1;
                }
                frame += 1;
            }
            _ => {
                let head = pictures.get_runtime_info().expect("head").headIndex;
                if head > frame + 3 {
                    missing += head - frame;
                    frame = head;
                }
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        while let Ok(data) = sounds.get_samples_non_blocking(sample + SOUND_BLOCK, SOUND_BLOCK as usize) {
            if sounds.get_runtime_info().expect("head").headIndex < sample + SOUND_BLOCK {
                break;
            }
            let (first, second) = data.channel_data(0).expect("channel");
            for (position, bytes) in first.chunks_exact(4).chain(second.chunks_exact(4)).enumerate() {
                let value = f32::from_le_bytes(bytes.try_into().expect("sample"));
                let at = sample + position as u64;
                peak = peak.max(value.abs());
                if value.abs() > CLICK_LEVEL {
                    if at > last_loud + 4800 {
                        clicks.push((at, value));
                    }
                    last_loud = at;
                }
            }
            sample += SOUND_BLOCK;
        }
        // the engine flow at the sample of each white picture, once it is written (within its two second ring)
        while let (Some(&flash), Some(ring)) = (flashes.get(checked), &ring) {
            if sample < sample_of_frame(flash) + 4800 {
                break;
            }
            let bytes = std::fs::read(ring).expect("ring");
            let length = bytes.len() as u64 / 8;
            let at = sample_of_frame(flash).saturating_add_signed(-clock_samples);
            let read = |sample: u64| f32::from_le_bytes(bytes[(sample % length) as usize * 4..][..4].try_into().expect("sample"));
            let before = (1..=48).map(|back| read(at - back).abs()).fold(0.0, f32::max);
            engine_checks.push((read(at), before));
            checked += 1;
        }
    }
    println!("rate {numerator}/{denominator}; {} white pictures, {} clicks, {missing} pictures not seen, {black} black pictures, sound peak {:.2} dBFS", flashes.len(), clicks.len(), 20.0 * peak.log10());
    for (number, &flash) in flashes.iter().enumerate() {
        let wanted = sample_of_frame(flash);
        let nearest = clicks.iter().min_by_key(|click| click.0.abs_diff(wanted));
        let since = if number == 0 { 0 } else { flash - flashes[number - 1] };
        let offset = nearest.map(|click| click.0 as i64 - wanted as i64);
        let level = nearest.map(|click| click.1);
        println!("white picture {flash} (+{since} frames): click offset {offset:?} samples, first level {level:?}; engine flow (at the sample, loudest before it) {:?}", engine_checks.get(number));
    }
}

/// Where the reading of the sound begins: a little before `wanted`, on what is already written.
fn sound_start(sounds: &mxl::SamplesReader, wanted: u64) -> u64 {
    sounds.get_runtime_info().map_or(wanted, |runtime| runtime.headIndex.saturating_sub(SOUND_BLOCK).min(wanted))
}
