// Copyright (c) 2016 Tony Kuzub. All rights reserved. Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). Distribution and reuse, in part or in any form, is strictly frowned upon; usage and permissions: 1@like.audio
//! A cart file into 48 kHz stereo (symphonia: WAV, AIFF, FLAC, MP3, AAC / M4A, ALAC, Ogg Vorbis), and its length
//! without decoding it (the library's list).

use std::fs::File;
use std::path::Path;
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{DecoderOptions, CODEC_TYPE_NULL};
use symphonia::core::errors::Error;
use symphonia::core::formats::{FormatOptions, FormatReader};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

/// The file kinds the library lists.
pub const EXTS: [&str; 10] = ["wav", "wave", "aif", "aiff", "flac", "mp3", "m4a", "aac", "ogg", "oga"];

fn open(path: &Path) -> Result<Box<dyn FormatReader>, String> {
    let f = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mss = MediaSourceStream::new(Box::new(f), Default::default());
    let mut hint = Hint::new();
    if let Some(x) = path.extension().and_then(|x| x.to_str()) {
        hint.with_extension(x);
    }
    let p = symphonia::default::get_probe()
        .format(&hint, mss, &FormatOptions { enable_gapless: true, ..Default::default() }, &MetadataOptions::default())
        .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(p.format)
}

/// The length in seconds, from the container (0 when it does not say).
pub fn seconds(path: &Path) -> f64 {
    let Ok(fmt) = open(path) else { return 0.0 };
    let Some(t) = fmt.default_track() else { return 0.0 };
    let p = &t.codec_params;
    match (p.n_frames, p.sample_rate) {
        (Some(n), Some(sr)) if sr > 0 => n as f64 / sr as f64,
        _ => 0.0,
    }
}

/// The whole file as interleaved stereo f32 at `rate` (mono doubled, more than two channels: the first two).
pub fn decode(path: &Path, rate: u32) -> Result<Vec<f32>, String> {
    let mut fmt = open(path)?;
    let track = fmt.tracks().iter().find(|t| t.codec_params.codec != CODEC_TYPE_NULL).ok_or("no audio track")?;
    let id = track.id;
    let mut dec = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let mut src_rate = track.codec_params.sample_rate.unwrap_or(rate);
    let mut out: Vec<f32> = Vec::new();
    let mut buf: Option<SampleBuffer<f32>> = None;
    loop {
        let pkt = match fmt.next_packet() {
            Ok(p) => p,
            Err(Error::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(Error::ResetRequired) => break,
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        if pkt.track_id() != id {
            continue;
        }
        let audio = match dec.decode(&pkt) {
            Ok(a) => a,
            Err(Error::DecodeError(_)) => continue, // a bad packet: skip it
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        let spec = *audio.spec();
        src_rate = spec.rate;
        let ch = spec.channels.count().max(1);
        let b = buf.get_or_insert_with(|| SampleBuffer::new(audio.capacity() as u64, spec));
        if b.capacity() < audio.capacity() * ch {
            *b = SampleBuffer::new(audio.capacity() as u64, spec);
        }
        b.copy_interleaved_ref(audio);
        for fr in b.samples().chunks(ch) {
            let l = fr[0];
            let r = if ch > 1 { fr[1] } else { l };
            out.push(l);
            out.push(r);
        }
    }
    Ok(if src_rate == rate { out } else { resample(&out, src_rate, rate) })
}

/// Linear interpolation from `from` to `to` (interleaved stereo).
fn resample(x: &[f32], from: u32, to: u32) -> Vec<f32> {
    let n = x.len() / 2;
    if n == 0 {
        return Vec::new();
    }
    let m = (n as u64 * to as u64 / from.max(1) as u64) as usize;
    let step = from as f64 / to as f64;
    let mut y = Vec::with_capacity(m * 2);
    for k in 0..m {
        let t = k as f64 * step;
        let i = (t as usize).min(n - 1);
        let j = (i + 1).min(n - 1);
        let f = (t - i as f64) as f32;
        for c in 0..2 {
            y.push(x[i * 2 + c] * (1.0 - f) + x[j * 2 + c] * f);
        }
    }
    y
}

#[cfg(test)]
mod tests {
    #[test]
    fn resamples_to_length() {
        let x = vec![0.0f32; 44_100 * 2];
        assert_eq!(super::resample(&x, 44_100, 48_000).len(), 48_000 * 2);
    }
}
