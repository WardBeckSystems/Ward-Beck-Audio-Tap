// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The HLS (HTTP (HyperText Transfer Protocol) Live Streaming) watch: the Tap reads each new segment of an HLS stream for Nielsen ID3 tags.
//!
//! Why a separate file: the read of an HLS stream is one job with its own thread. lib.rs re-exports `watch_hls`;
//! plugin.rs calls it for POST /api/watermark {"hls"}.

use std::collections::HashSet;
use std::sync::atomic::Ordering;
use std::time::Duration;
use wbs_watermark::hls;

use crate::{add, record, set, MAXIMUM_BYTES};

/// Reads a URL (Uniform Resource Locator), at most 64 MiB, with a time limit of 15 s. Why: the HLS watch reads playlists and segments.
fn get(url: &str) -> Result<Vec<u8>, String> {
    let response = ureq::get(url).timeout(Duration::from_secs(15)).call().map_err(|error| error.to_string())?;
    let mut buffer = Vec::new();
    std::io::Read::read_to_end(&mut std::io::Read::take(response.into_reader(), MAXIMUM_BYTES), &mut buffer).map_err(|error| error.to_string())?;
    Ok(buffer)
}

/// Starts a watch of an HLS stream on its own thread: it reads each new segment for Nielsen ID3 tags.
/// Why: POST /api/watermark {"hls"} calls it. A URL that is not http:// or https:// gives `Err`.
pub fn watch_hls(url: &str) -> Result<String, String> {
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err("an HLS playlist URL (http:// or https://)".into());
    }
    let (id, status, found, stop_flag) = add("hls", url)?;
    let base = url.to_string();
    let watch_id = id.clone();
    std::thread::Builder::new()
        .name("wbs-watermark-hls".into())
        .spawn(move || {
            let mut playlist = base.clone();
            let mut seen: HashSet<u64> = HashSet::new();
            let mut segments = 0u64;
            while !stop_flag.load(Ordering::SeqCst) && !wbs_common::shutdown_flag().load(Ordering::SeqCst) {
                let wait = match get(&playlist).map(|bytes| String::from_utf8_lossy(&bytes).into_owned()) {
                    Err(error) => {
                        set(&status, format!("playlist: {error}"));
                        10.0
                    }
                    Ok(text) => {
                        if let Some(variant) = hls::variants(&playlist, &text).into_iter().next() {
                            playlist = variant; // A master playlist: follow its variant with the lowest bandwidth.
                            continue;
                        }
                        let media = hls::media(&playlist, &text);
                        // A live stream starts at the newest segment. A VOD reads all segments.
                        let skip_to = if seen.is_empty() && !media.ended { media.segments.len().saturating_sub(1) } else { 0 };
                        for (segment_index, segment) in media.segments.iter().enumerate().skip(skip_to) {
                            let sequence = media.sequence + segment_index as u64;
                            if !seen.insert(sequence) || stop_flag.load(Ordering::SeqCst) {
                                continue;
                            }
                            match get(segment) {
                                Ok(bytes) => {
                                    segments += 1;
                                    record(&watch_id, &found, wbs_watermark::nielsen_in_segment(&bytes, wbs_watermark::now_milliseconds()));
                                }
                                Err(error) => set(&status, format!("segment {sequence}: {error}")),
                            }
                        }
                        let found_count = *found.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                        set(&status, format!("ID3 · {segments} segments read · {found_count} found{}", if media.ended { " · ended" } else { "" }));
                        if media.ended {
                            break;
                        }
                        (media.target_duration_seconds / 2.0).clamp(1.0, 10.0)
                    }
                };
                std::thread::sleep(Duration::from_secs_f64(wait));
            }
        })
        .map_err(|error| error.to_string())?;
    Ok(id)
}

/// The unit test of the URL check.
#[cfg(test)]
mod tests {
    use super::*;

    /// Checks that a watch needs an http:// or https:// URL.
    #[test]
    fn hls_needs_a_url() {
        assert!(watch_hls("file:///etc/passwd").is_err());
    }
}
