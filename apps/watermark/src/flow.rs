// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The flow watch: the audio of an MXL (Media eXchange Layer) or receiver flow goes to the PCM (Pulse-Code Modulation) decoder.
//!
//! Why a separate file: the read of a flow is one job with its own thread. lib.rs re-exports `watch_flow`; plugin.rs
//! calls it for POST /api/watermark {"flow"}.
//!
//! Any audio (user, 2026-12-13: "i should be able to route any audio into a neilsen"): a watch takes any flow of
//! GET /api/racks/flows, the list that every source picker of the XTM (Ward-Beck XTM console) shows. That is each MXL flow of every domain
//! (router outputs and insert returns, the console's MASTER / auxiliary / SUB outputs, COMS lines, places, generators,
//! NDI (Network Device Interface) receive, the CLD (Crazy Long Delay) and cart players …), the AES67 receivers (receive 1 … 16) and the browser ingests (WEB BROWSER RECEIVER
//! = wbs-flow-browser-tab, WEB BROWSER microphone = wbs-flow-browser-mic, which carries any sound-card input of the browser).
//! The Tap's own sound-card input comes in on the master flow (the capture bridge of apps/mxl). So every source is a
//! flow here; nothing else needs its own path.
//!
//! The channels: the decoder takes channels 1 and 2 of the flow (`PROGRAM`): L / R of a stereo or 5.1 flow
//! (L R C LFE (Low-Frequency Effects) Ls Rs), the first pair of a wider flow, or the one channel of a mono flow. Why: a program is encoded on
//! its front pair, and a licensed decoder takes mono or stereo, not 6 … 64 channels.

use std::sync::atomic::Ordering;
use wbs_plugin::services;
use wbs_watermark::PcmDecoder;

use crate::{add, record, set, TICK};

/// The most channels that go to the decoder: channels 1 and 2 of the flow. Why: see the head of this file.
const PROGRAM: usize = 2;

/// Gives the new audio of `flow_id` since `since` (the receivers first, then MXL), as the /pcm route reads it.
/// Why: a watch reads any flow through the services, with no direct dependency on those plugins.
fn pcm(flow_id: &str, since: i64) -> Option<wbs_common::PcmChunk> {
    services::receivers().pcm(flow_id, since, 9600).unwrap_or_else(|| services::mxl().flow_pcm(flow_id, since, 9600))
}

/// Gives the number of channels that the decoder takes from a flow of `channels`. Why: see `PROGRAM`.
fn taken(channels: usize) -> usize {
    channels.clamp(1, PROGRAM)
}

/// Splits planar little-endian Float32 (one channel after the other) into the channels that the decoder takes
/// (channels 1 and 2, see `PROGRAM`). Why: the PCM decoder takes one slice for each channel.
fn planar(chunk: &wbs_common::PcmChunk) -> Vec<Vec<f32>> {
    let frame_count = chunk.frames;
    (0..taken(chunk.channels))
        .map(|channel| {
            let start = channel * frame_count * 4;
            chunk.payload
                .get(start..start + frame_count * 4)
                .map(|bytes| bytes.chunks_exact(4).map(|sample_bytes| f32::from_le_bytes([sample_bytes[0], sample_bytes[1], sample_bytes[2], sample_bytes[3]])).collect())
                .unwrap_or_default()
        })
        .collect()
}

/// Feeds one chunk of a flow (its channels 1 and 2) to the decoder and gives what it found.
/// Why: one step of the watch, apart from the thread, so that the test feeds it a chunk.
fn feed(decoder: &mut PcmDecoder, chunk: &wbs_common::PcmChunk) -> Vec<wbs_watermark::Detection> {
    let channels = planar(chunk);
    let channel_slices: Vec<&[f32]> = channels.iter().map(Vec::as_slice).collect();
    decoder.push_planar(&channel_slices, wbs_watermark::now_milliseconds())
}

/// Gives the channels that the decoder reads, as text ("1", "1-2"). Why: the status of a watch says which.
fn channels_text(channels: usize) -> String {
    if taken(channels) == 1 { "1".into() } else { format!("1-{}", taken(channels)) }
}

/// Starts a watch of a flow on its own thread: the audio goes to the PCM decoder.
/// Why: POST /api/watermark {"flow"} calls it. An unknown flow or a second watch of it gives `Err`.
pub fn watch_flow(flow_id: &str) -> Result<String, String> {
    let first = pcm(flow_id, -1).ok_or_else(|| format!("no flow {flow_id}"))?;
    let (id, status, found, stop_flag) = add("flow", flow_id)?;
    let flow = flow_id.to_string();
    let watch_id = id.clone();
    std::thread::Builder::new()
        .name("wbs-watermark-flow".into())
        .spawn(move || {
            let mut decoder = PcmDecoder::new(first.sample_rate, taken(first.channels));
            if !decoder.active() {
                set(&status, decoder.status.clone());
                return; // With no decoder, nothing can be found. The watch stays in the list with the reason.
            }
            let mut cursor = first.cursor;
            let mut idle = 0u32;
            while !stop_flag.load(Ordering::SeqCst) && !wbs_common::shutdown_flag().load(Ordering::SeqCst) {
                std::thread::sleep(TICK);
                let Some(chunk) = pcm(&flow, cursor) else {
                    set(&status, "flow gone");
                    idle += 1;
                    continue;
                };
                cursor = chunk.cursor;
                if chunk.frames == 0 {
                    idle += 1;
                    if idle == 50 {
                        set(&status, "no audio");
                    }
                    continue;
                }
                idle = 0;
                if chunk.sample_rate != decoder.sample_rate() || taken(chunk.channels) != decoder.channels() {
                    decoder = PcmDecoder::new(chunk.sample_rate, taken(chunk.channels));
                }
                let detections = feed(&mut decoder, &chunk);
                set(&status, format!("{} · ch {} of {} · {} Hz · {:.0} s", decoder.status, channels_text(chunk.channels), chunk.channels, chunk.sample_rate, decoder.seconds_in()));
                record(&watch_id, &found, detections);
            }
        })
        .map_err(|error| error.to_string())?;
    Ok(id)
}

/// The unit tests of the channels taken and of a watch of any flow.
#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use std::sync::{Arc, Mutex};

    /// Gives a planar chunk of `channel_count` channels × `frames`, where each sample is its channel number + 1.
    fn chunk(channel_count: usize, frames: usize) -> wbs_common::PcmChunk {
        let payload = (0..channel_count).flat_map(|channel| (0..frames).flat_map(move |_| ((channel + 1) as f32).to_le_bytes())).collect();
        wbs_common::PcmChunk { payload, cursor: 0, channels: channel_count, sample_rate: 48000, frames }
    }

    /// Checks that `planar` splits the payload into channels.
    #[test]
    fn planar_le_float() {
        let mut payload = Vec::new();
        for value in [1.0f32, 2.0, 3.0, 4.0, 5.0, 6.0] {
            payload.extend(value.to_le_bytes());
        }
        let chunk = wbs_common::PcmChunk { payload, cursor: 0, channels: 2, sample_rate: 48000, frames: 3 };
        assert_eq!(planar(&chunk), vec![vec![1.0, 2.0, 3.0], vec![4.0, 5.0, 6.0]]);
    }

    /// A stand-in decoder that keeps the interleaved audio it got. Why: the test sees which channels went in.
    struct Keep(Arc<Mutex<Vec<f32>>>);
    impl wbs_watermark::pcm::Backend for Keep {
        fn push(&mut self, interleaved: &[f32], _frames: usize) -> Vec<(String, String, f64, f32)> {
            self.0.lock().unwrap().extend_from_slice(interleaved);
            Vec::new()
        }
    }

    /// Checks that the decoder gets channels 1 and 2 of a 5.1 or 16-channel flow, and the one channel of a mono flow.
    /// Why: any flow can be a source now; the decoder takes the front pair only (see `PROGRAM`).
    #[test]
    fn decoder_takes_channels_1_and_2_of_any_width() {
        for (channel_count, want) in [(1usize, vec![1.0f32, 1.0]), (6, vec![1.0, 2.0, 1.0, 2.0]), (16, vec![1.0, 2.0, 1.0, 2.0])] {
            let got = Arc::new(Mutex::new(Vec::new()));
            let mut decoder = PcmDecoder::with_backend(48000, taken(channel_count), Box::new(Keep(got.clone())), "stand-in");
            feed(&mut decoder, &chunk(channel_count, 2));
            assert_eq!(*got.lock().unwrap(), want, "{channel_count} ch");
        }
        assert_eq!((channels_text(1), channels_text(2), channels_text(64)), ("1".into(), "1-2".into(), "1-2".into()));
    }

    /// The reads of the stand-in MXL service. Why: the test checks that the watch read its source.
    static READS: AtomicUsize = AtomicUsize::new(0);
    /// A stand-in MXL service with one flow, COMS Line 3 (1 channel), which is not one of the old few of the picker.
    struct OneFlow;
    impl services::Mxl for OneFlow {
        fn flow_pcm(&self, flow_id: &str, _since: i64, _maximum_frames: usize) -> Option<wbs_common::PcmChunk> {
            (flow_id == "wbs-coms-line3").then(|| {
                READS.fetch_add(1, Ordering::SeqCst);
                chunk(1, 480)
            })
        }
    }

    /// Checks that a watch of a source that the old picker did not offer (an INTERCOM line) starts, reads its flow and
    /// stops, and that a flow that does not exist gives an error. Why: user, 2026-12-13: "route any audio into a neilsen".
    #[test]
    fn any_flow_can_be_watched_and_is_read() {
        let _one = crate::TEST_STATE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        services::provide_mxl(Box::new(OneFlow));
        assert!(watch_flow("wbs-no-such-flow").is_err());
        let id = watch_flow("wbs-coms-line3").expect("the watch starts");
        assert_eq!(id, "flow:wbs-coms-line3");
        assert!(READS.load(Ordering::SeqCst) >= 1, "the watch read its source");
        let snapshot = crate::snapshot(0);
        assert!(snapshot["watches"].as_array().unwrap().iter().any(|watch| watch["id"] == id && watch["source"] == "wbs-coms-line3"));
        assert_eq!(crate::devices().iter().find(|device| device.id == id).map(|found_device| found_device.reads.clone()), Some(vec!["wbs-coms-line3".to_string()]));
        assert!(crate::stop(&id));
    }
}
