// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The engine finds and reads an audio flow that a real libmxl wrote, the library of MXL (Media eXchange Layer)
//! (WardBeckSystems/WBSps.ca-Site-building-tools#132).
//!
//! It is ignored, so that a run without libmxl does not count as passed. Build libmxl with linux/build-mxl-sdk.sh, or
//! give the path of another one in WBS_MXL_SO, then: cargo test -p wbs-mxl-app -- --ignored
//!
//! Why a separate program: the engine is one for each process. The engine reads the files of libmxl by their layout, with
//! no library, so a new libmxl can break it with no error. (apps/mxl-sdk/tests has the reader and writer of the SDK (Software Development Kit).)
#![cfg(unix)]

use wbs_plugin::services;

const RATE: u32 = 48_000;
const BLOCK: usize = 480;
const FLOW: &str = "5fbec3b1-1b0f-417d-9059-8b94a47197ee";

/// The sample of channel `channel` at index `index`. No two near samples are the same.
fn sample_at(index: u64, channel: usize) -> f32 {
    let step = (index % 1000) as f32 / 2048.0;
    if channel == 0 { step } else { -step }
}

#[test]
#[ignore = "needs libmxl: linux/build-mxl-sdk.sh"]
fn the_engine_reads_a_flow_of_a_real_libmxl() {
    let base = std::path::PathBuf::from(wbs_common::shared_memory_base());
    assert!(base.starts_with(std::env::temp_dir()), "never the rings of a running Tap: {}", base.display());
    let library = std::env::var_os("WBS_MXL_SO").map(std::path::PathBuf::from).unwrap_or_else(mxl::config::get_mxl_so_path);
    let api = mxl::load_api(&library).unwrap_or_else(|error| panic!("libmxl is not loaded ({}): {error}", library.display()));
    let domain = base.join("domain-of-another-writer");
    std::fs::create_dir_all(&domain).unwrap();
    let instance = mxl::MxlInstance::new(api, &domain.to_string_lossy(), "").unwrap();
    let definition = serde_json::json!({
        "id": FLOW, "description": "engine test", "label": "ANOTHER WRITER", "parents": [],
        "tags": {"urn:x-nmos:tag:grouphint/v1.0": ["Ward-Beck:TEST"]},
        "format": "urn:x-nmos:format:audio", "media_type": "audio/float32",
        "sample_rate": {"numerator": RATE, "denominator": 1}, "channel_count": 2, "bit_depth": 32,
    });
    let writer = instance.create_flow_writer(&definition.to_string(), None).and_then(|(flow_writer, _, _)| flow_writer.to_samples_writer()).unwrap();
    let rate = mxl::Rational { numerator: i64::from(RATE), denominator: 1 };
    let first = instance.get_current_index(&rate) - 20 * BLOCK as u64;
    let mut end = first;
    for _ in 0..20 {
        end += BLOCK as u64; // the index after the last sample of the block
        let mut access = writer.open_samples(end, BLOCK).unwrap();
        for channel in 0..2 {
            let (first_part, second_part) = access.channel_data_mut(channel).unwrap();
            let samples = (end - BLOCK as u64..end).map(|index| sample_at(index, channel).to_le_bytes());
            for (bytes, sample) in first_part.chunks_exact_mut(4).chain(second_part.chunks_exact_mut(4)).zip(samples) {
                bytes.copy_from_slice(&sample);
            }
        }
        access.commit().unwrap();
    }

    wbs_mxl_app::plug();
    let facts = services::mxl().flow_information(FLOW).expect("the engine finds the flow");
    assert_eq!((facts.label.as_str(), facts.channel_count, facts.sample_rate), ("ANOTHER WRITER", 2, RATE));
    let reader = instance.create_flow_reader(FLOW).unwrap();
    let ring = reader.get_info().unwrap().config.continuous().unwrap().bufferLength as usize;
    assert_eq!(facts.buffer_length, ring, "the ring length of the file header");
    assert_eq!(services::mxl().write_head(FLOW), Some((end % ring as u64) as usize), "the head of the file header");
    let read = services::mxl().read_planar(FLOW, (first % ring as u64) as usize, 20 * BLOCK);
    let expected: Vec<Vec<f32>> = (0..2).map(|channel| (first..end).map(|index| sample_at(index, channel)).collect()).collect();
    assert_eq!(read, expected);
}
