// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! One look at the newest grain of an MXL (Media eXchange Layer) video or data flow: its head index, the mean luma of
//! a v210 (10-bit 4:2:2 uncompressed video) picture and a fingerprint of its bytes.
//!
//! Why: the M445 changeover judges LOST (the head stands still), BLACK (mean luma) and FROZEN (the same fingerprint)
//! on both of its inputs, with no picture decoder, no outside program and no page open.
//!
//! Why a separate file: data.rs reads ANC (Ancillary data) payloads; this reads any grain and keeps nothing of it.
//! Unix only.

use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use wbs_plugin::services::PictureProbe;

use crate::sdk::{domain_of, instance};

/// Every n-th picture line is measured. Why: 135 lines of a 1080-line picture give its mean luma at little cost.
const LINE_STEP: usize = 8;
/// A reader opens again after this time. Why: a flow that its writer made again is found, and a removed one fails.
const OPEN_AGAIN: Duration = Duration::from_secs(5);

/// One open grain reader, the picture width of its flow definition (None: not v210) and when it was opened.
struct PictureReader {
    reader: mxl::GrainReader,
    width: Option<usize>,
    opened: Instant,
}

/// The open readers, by flow id. Why: a reader opens once and looks many times.
fn readers() -> &'static Mutex<HashMap<String, PictureReader>> {
    static READERS: OnceLock<Mutex<HashMap<String, PictureReader>>> = OnceLock::new();
    READERS.get_or_init(Default::default)
}

/// Looks at `flow_id` wherever it is on this machine. Why: `services::MxlSdk::picture_probe`.
pub fn picture_probe(flow_id: &str) -> Result<PictureProbe, String> {
    let domain = domain_of(flow_id).ok_or_else(|| format!("no MXL flow {flow_id} on this machine"))?;
    probe_in(&domain, flow_id)
}

/// Gives the picture width of a v210 flow definition. Why: the line length of the grain follows from it.
fn width_of(definition: &Value) -> Option<usize> {
    (definition["media_type"] == "video/v210").then(|| definition["frame_width"].as_u64()).flatten().map(|width| width as usize)
}

/// Gives the mean luma of a v210 grain, per cent of the legal range (code 64 to 940), from every `LINE_STEP`-th line.
/// v210 packs 6 pixels into four 32-bit words; a line is padded to a multiple of 128 bytes. None when no line is whole.
fn mean_luma_percent(payload: &[u8], width: usize) -> Option<f64> {
    let line_bytes = width.div_ceil(48) * 128;
    let (mut sum, mut count) = (0u64, 0u64);
    for line in payload.chunks_exact(line_bytes.max(1)).step_by(LINE_STEP) {
        for group in line.chunks_exact(16).take(width / 6) {
            let word = |number: usize| u32::from_le_bytes([group[number * 4], group[number * 4 + 1], group[number * 4 + 2], group[number * 4 + 3]]);
            let (first, second, third, fourth) = (word(0), word(1), word(2), word(3));
            for luma in [first >> 10, second, second >> 20, third >> 10, fourth, fourth >> 20] {
                sum += u64::from(luma & 0x3ff);
                count += 1;
            }
        }
    }
    (count > 0).then(|| ((sum as f64 / count as f64 - 64.0) / 8.76).clamp(0.0, 100.0))
}

/// Gives a number made from every byte of the grain (the FNV (Fowler-Noll-Vo) hash, eight bytes at a time).
fn fingerprint(payload: &[u8]) -> u64 {
    let mut eights = payload.chunks_exact(8);
    let mut hash = eights.by_ref().fold(0xcbf2_9ce4_8422_2325u64, |hash, eight| {
        (hash ^ u64::from_le_bytes(eight.try_into().unwrap_or_default())).wrapping_mul(0x0000_0100_0000_01b3)
    });
    for &byte in eights.remainder() {
        hash = (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// Looks at the flow `flow_id` of domain `domain`. Why: the test looks in a domain of its own.
pub(crate) fn probe_in(domain: &Path, flow_id: &str) -> Result<PictureProbe, String> {
    let mut open = readers().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if open.get(flow_id).is_none_or(|kept| kept.opened.elapsed() > OPEN_AGAIN) {
        open.remove(flow_id);
        let instance_handle = instance(domain).ok_or_else(|| format!("NO SDK: {}", crate::sdk::load_error()))?;
        let reader = instance_handle
            .create_flow_reader(flow_id)
            .and_then(|flow_reader| flow_reader.to_grain_reader())
            .map_err(|error| format!("cannot read the flow {flow_id}: {error}"))?;
        let definition = std::fs::read(domain.join(format!("{flow_id}.mxl-flow")).join("flow_def.json")).ok().and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
        open.insert(flow_id.to_string(), PictureReader { reader, width: definition.as_ref().and_then(width_of), opened: Instant::now() });
    }
    let kept = open.get(flow_id).ok_or("no reader")?;
    let head = match kept.reader.get_runtime_info() {
        Ok(information) => information.headIndex,
        Err(error) => {
            open.remove(flow_id);
            return Err(format!("flow {flow_id}: {error}"));
        }
    };
    let mut probe = PictureProbe { head, ..PictureProbe::default() };
    // The newest grain may still be in writing: then the one before it.
    for index in [head, head.saturating_sub(1)] {
        let Ok(grain) = kept.reader.get_grain_non_blocking(index) else { continue };
        if grain.payload.len() < grain.total_size || grain.flags & 1 != 0 {
            continue;
        }
        probe.luma_percent = kept.width.and_then(|width| mean_luma_percent(grain.payload, width));
        probe.fingerprint = fingerprint(grain.payload);
        break;
    }
    Ok(probe)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const WIDTH: usize = 96;
    const LINES: usize = 16;

    /// A v210 picture of one luma code, chroma at its middle.
    fn picture(luma: u32) -> Vec<u8> {
        let words = [512 | (luma << 10) | (512 << 20), luma | (512 << 10) | (luma << 20), 512 | (luma << 10) | (512 << 20), luma | (512 << 10) | (luma << 20)];
        let group: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
        group.repeat(WIDTH.div_ceil(48) * 128 / 16 * LINES)
    }

    #[test]
    fn the_mean_luma_of_black_grey_and_white() {
        for (code, percent) in [(64, 0.0), (502, 50.0), (940, 100.0)] {
            let measured = mean_luma_percent(&picture(code), WIDTH).unwrap();
            assert!((measured - percent).abs() < 0.01, "code {code}: {measured}");
        }
        assert_eq!(mean_luma_percent(&[0; 10], WIDTH), None);
        assert_ne!(fingerprint(&picture(64)), fingerprint(&picture(65)));
        assert_eq!(width_of(&json!({"media_type": "video/v210", "frame_width": 1920})), Some(1920));
        assert_eq!(width_of(&json!({"media_type": "video/smpte291"})), None);
    }

    /// Writes a small v210 flow through libmxl and looks at it. It is ignored, so that a run without libmxl does not
    /// count as passed (see data.rs).
    #[test]
    #[ignore = "needs libmxl: linux/build-mxl-sdk.sh"]
    fn a_video_flow_written_through_the_sdk_is_probed() {
        assert!(crate::sdk::api().is_some(), "libmxl is not loaded: {}", crate::sdk::load_error());
        let root = std::env::temp_dir().join(format!("wbs-mxl-picture-test-{}", std::process::id()));
        let domain = root.join("domain-test");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&domain).unwrap();
        let id = "5fbec3b1-1b0f-417d-9059-8b94a47197ed";
        let definition = json!({
            "id": id, "description": "changeover probe test", "label": "PICTURE TEST", "parents": [],
            "tags": {"urn:x-nmos:tag:grouphint/v1.0": ["Ward-Beck:TEST"]},
            "format": "urn:x-nmos:format:video", "media_type": "video/v210",
            "grain_rate": {"numerator": 50, "denominator": 1}, "frame_width": WIDTH, "frame_height": LINES,
            "interlace_mode": "progressive", "colorspace": "BT709",
            "components": [{"name": "Y", "width": WIDTH, "height": LINES, "bit_depth": 10},
                {"name": "Cb", "width": WIDTH / 2, "height": LINES, "bit_depth": 10},
                {"name": "Cr", "width": WIDTH / 2, "height": LINES, "bit_depth": 10}],
        });
        let instance_handle = instance(&domain).expect("an instance");
        let writer = instance_handle.create_flow_writer(&definition.to_string(), None).and_then(|(flow_writer, _, _)| flow_writer.to_grain_writer()).expect("a video flow");
        let rate = mxl::Rational { numerator: 50, denominator: 1 };
        let start = instance_handle.get_current_index(&rate);
        let write = |index: u64, code: u32| {
            let mut access = writer.open_grain(index).unwrap();
            let bytes = picture(code);
            let payload = access.payload_mut();
            let used = bytes.len().min(payload.len());
            payload[..used].copy_from_slice(&bytes[..used]);
            let slices = access.total_slices();
            access.commit(slices).unwrap();
        };
        write(start, 502);
        let grey = probe_in(&domain, id).unwrap();
        assert!((grey.luma_percent.unwrap() - 50.0).abs() < 0.01, "{grey:?}");
        write(start + 1, 502);
        let held = probe_in(&domain, id).unwrap();
        assert!(held.head > grey.head && held.fingerprint == grey.fingerprint, "a new grain of the same picture: {held:?}");
        write(start + 2, 64);
        let black = probe_in(&domain, id).unwrap();
        assert!(black.luma_percent.unwrap() < 0.01 && black.fingerprint != grey.fingerprint, "{black:?}");
        assert!(probe_in(&domain, "00000000-0000-0000-0000-000000000000").is_err());
        readers().lock().unwrap().remove(id);
        let _ = std::fs::remove_dir_all(&root);
    }
}
