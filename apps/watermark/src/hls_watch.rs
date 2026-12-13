// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The HLS watch: the Tap reads each new segment of an HLS stream for Nielsen ID3 tags.
//!
//! Why a separate file: the read of an HLS stream is one job with its own thread. lib.rs re-exports `watch_hls`;
//! plugin.rs calls it for POST /api/watermark {"hls"}.

use std::collections::HashSet;
use std::sync::atomic::Ordering;
use std::time::Duration;
use wbs_watermark::hls;

use crate::{add, record, set, MAX_BYTES};

/// Reads a URL, max. 64 MiB, with a time limit of 15 s. Why: the HLS watch reads playlists and segments.
fn get(url: &str) -> Result<Vec<u8>, String> {
    let r = ureq::get(url).timeout(Duration::from_secs(15)).call().map_err(|e| e.to_string())?;
    let mut buf = Vec::new();
    std::io::Read::read_to_end(&mut std::io::Read::take(r.into_reader(), MAX_BYTES), &mut buf).map_err(|e| e.to_string())?;
    Ok(buf)
}

/// Starts a watch of an HLS stream on its own thread: it reads each new segment for Nielsen ID3 tags.
/// Why: POST /api/watermark {"hls"} calls it. A URL that is not http:// or https:// gives `Err`.
pub fn watch_hls(url: &str) -> Result<String, String> {
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err("an HLS playlist URL (http:// or https://)".into());
    }
    let (id, status, found, stop_flag) = add("hls", url)?;
    let base = url.to_string();
    let wid = id.clone();
    std::thread::Builder::new()
        .name("wbs-watermark-hls".into())
        .spawn(move || {
            let mut playlist = base.clone();
            let mut seen: HashSet<u64> = HashSet::new();
            let mut segments = 0u64;
            while !stop_flag.load(Ordering::SeqCst) && !wbs_common::shutdown_flag().load(Ordering::SeqCst) {
                let wait = match get(&playlist).map(|b| String::from_utf8_lossy(&b).into_owned()) {
                    Err(e) => {
                        set(&status, format!("playlist: {e}"));
                        10.0
                    }
                    Ok(text) => {
                        if let Some(v) = hls::variants(&playlist, &text).into_iter().next() {
                            playlist = v; // A master playlist: follow its variant with the lowest bandwidth.
                            continue;
                        }
                        let m = hls::media(&playlist, &text);
                        // A live stream starts at the newest segment. A VOD reads all segments.
                        let skip_to = if seen.is_empty() && !m.ended { m.segments.len().saturating_sub(1) } else { 0 };
                        for (i, seg) in m.segments.iter().enumerate().skip(skip_to) {
                            let seq = m.sequence + i as u64;
                            if !seen.insert(seq) || stop_flag.load(Ordering::SeqCst) {
                                continue;
                            }
                            match get(seg) {
                                Ok(bytes) => {
                                    segments += 1;
                                    record(&wid, &found, wbs_watermark::nielsen_in_segment(&bytes, wbs_watermark::now_ms()));
                                }
                                Err(e) => set(&status, format!("segment {seq}: {e}")),
                            }
                        }
                        let n = *found.lock().unwrap_or_else(|e| e.into_inner());
                        set(&status, format!("ID3 · {segments} segments read · {n} found{}", if m.ended { " · ended" } else { "" }));
                        if m.ended {
                            break;
                        }
                        (m.target_s / 2.0).clamp(1.0, 10.0)
                    }
                };
                std::thread::sleep(Duration::from_secs_f64(wait));
            }
        })
        .map_err(|e| e.to_string())?;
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
