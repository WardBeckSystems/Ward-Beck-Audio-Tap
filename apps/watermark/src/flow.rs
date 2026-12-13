// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The flow watch: the audio of an MXL or receiver flow goes to the PCM decoder.
//!
//! Why a separate file: the read of a flow is one job with its own thread. lib.rs re-exports `watch_flow`; plugin.rs
//! calls it for POST /api/watermark {"flow"}.

use std::sync::atomic::Ordering;
use wbs_plugin::services;
use wbs_watermark::PcmDecoder;

use crate::{add, record, set, TICK};

/// Gives the new audio of `flow_id` since `since` (the receivers first, then MXL), as the /pcm route reads it.
/// Why: a watch reads any flow through the services, with no direct dependency on those plugins.
fn pcm(flow_id: &str, since: i64) -> Option<wbs_common::PcmChunk> {
    services::receivers().pcm(flow_id, since, 9600).unwrap_or_else(|| services::mxl().flow_pcm(flow_id, since, 9600))
}

/// Splits planar little-endian Float32 (one channel after the other) into channels.
/// Why: the PCM decoder takes one slice for each channel.
fn planar(c: &wbs_common::PcmChunk) -> Vec<Vec<f32>> {
    let n = c.frames;
    (0..c.channels)
        .map(|ch| {
            let start = ch * n * 4;
            c.payload
                .get(start..start + n * 4)
                .map(|b| b.chunks_exact(4).map(|x| f32::from_le_bytes([x[0], x[1], x[2], x[3]])).collect())
                .unwrap_or_default()
        })
        .collect()
}

/// Starts a watch of a flow on its own thread: the audio goes to the PCM decoder.
/// Why: POST /api/watermark {"flow"} calls it. An unknown flow or a second watch of it gives `Err`.
pub fn watch_flow(flow_id: &str) -> Result<String, String> {
    let first = pcm(flow_id, -1).ok_or_else(|| format!("no flow {flow_id}"))?;
    let (id, status, found, stop_flag) = add("flow", flow_id)?;
    let flow = flow_id.to_string();
    let wid = id.clone();
    std::thread::Builder::new()
        .name("wbs-watermark-flow".into())
        .spawn(move || {
            let mut dec = PcmDecoder::new(first.sample_rate, first.channels);
            if !dec.active() {
                set(&status, dec.status.clone());
                return; // With no decoder, nothing can be found. The watch stays in the list with the reason.
            }
            let mut cursor = first.cursor;
            let mut idle = 0u32;
            while !stop_flag.load(Ordering::SeqCst) && !wbs_common::shutdown_flag().load(Ordering::SeqCst) {
                std::thread::sleep(TICK);
                let Some(c) = pcm(&flow, cursor) else {
                    set(&status, "flow gone");
                    idle += 1;
                    continue;
                };
                cursor = c.cursor;
                if c.frames == 0 {
                    idle += 1;
                    if idle == 50 {
                        set(&status, "no audio");
                    }
                    continue;
                }
                idle = 0;
                if c.sample_rate != dec.sample_rate() || c.channels != dec.channels() {
                    dec = PcmDecoder::new(c.sample_rate, c.channels);
                }
                let ch = planar(&c);
                let refs: Vec<&[f32]> = ch.iter().map(Vec::as_slice).collect();
                let ds = dec.push_planar(&refs, wbs_watermark::now_ms());
                set(&status, format!("{} · {} ch {} Hz · {:.0} s", dec.status, c.channels, c.sample_rate, dec.seconds_in()));
                record(&wid, &found, ds);
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(id)
}

/// The unit test of `planar`.
#[cfg(test)]
mod tests {
    use super::*;

    /// Checks that `planar` splits the payload into channels.
    #[test]
    fn planar_le_float() {
        let mut payload = Vec::new();
        for v in [1.0f32, 2.0, 3.0, 4.0, 5.0, 6.0] {
            payload.extend(v.to_le_bytes());
        }
        let c = wbs_common::PcmChunk { payload, cursor: 0, channels: 2, sample_rate: 48000, frames: 3 };
        assert_eq!(planar(&c), vec![vec![1.0, 2.0, 3.0], vec![4.0, 5.0, 6.0]]);
    }
}
