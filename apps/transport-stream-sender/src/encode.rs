// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The coders: samples go into an FFmpeg child, and whole coded frames come back.
//!
//! Why frames and not bytes: each frame holds a known count of samples, so its presentation time is known from its
//! number. A coder gives its first frame some samples late (its priming), which [`priming`] tells.

use std::io::{Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, sync_channel, Receiver, SyncSender};

use crate::settings::Coding;

/// The most pieces of samples that wait for a coder. Why: a coder that stands still must not fill the memory.
const MOST_WAITING: usize = 256;

/// The samples of one channel in one coded frame.
pub fn frame_samples(coding: Coding) -> u64 {
    match coding {
        Coding::MpegLayerTwo => 1152,
        Coding::AdvancedAudio => 1024,
        Coding::DolbyDigital => 1536,
        Coding::Uncompressed => 960,
    }
}

/// The samples that FFmpeg's coder puts out before the first sample that went in.
pub fn priming(coding: Coding) -> u64 {
    match coding {
        Coding::MpegLayerTwo => 481,
        Coding::AdvancedAudio => 1024,
        Coding::DolbyDigital => 256,
        Coding::Uncompressed => 0,
    }
}

/// The length of the frame at the head of `bytes`, from its header. `None`: more bytes are needed. `Some(0)`: this
/// is not a frame.
fn frame_length(coding: Coding, bytes: &[u8], kilobits: u32) -> Option<usize> {
    if bytes.len() < 7 {
        return None;
    }
    let length = match coding {
        // 144 × bit rate / sample rate, and one byte more when the padding bit is set.
        Coding::MpegLayerTwo => {
            if bytes[0] != 0xff || bytes[1] & 0xe0 != 0xe0 {
                0
            } else {
                144 * kilobits as usize * 1000 / 48_000 + usize::from(bytes[2] & 2 != 0)
            }
        }
        // The 13-bit length of the ADTS (Audio Data Transport Stream) header.
        Coding::AdvancedAudio => {
            if bytes[0] != 0xff || bytes[1] & 0xf0 != 0xf0 {
                0
            } else {
                ((bytes[3] & 3) as usize) << 11 | (bytes[4] as usize) << 3 | bytes[5] as usize >> 5
            }
        }
        // At 48 kilohertz a frame of AC-3 has 4 bytes for each kilobit a second.
        Coding::DolbyDigital => {
            if bytes[..2] != [0x0b, 0x77] {
                0
            } else {
                4 * kilobits as usize
            }
        }
        Coding::Uncompressed => 0,
    };
    Some(length)
}

/// Takes the whole frames off the head of `waiting`; bytes that start no frame are passed over.
pub fn split_frames(coding: Coding, kilobits: u32, waiting: &mut Vec<u8>) -> Vec<Vec<u8>> {
    let mut frames = Vec::new();
    let mut position = 0;
    while let Some(length) = frame_length(coding, &waiting[position..], kilobits) {
        if length < 7 {
            position += 1;
        } else if position + length <= waiting.len() {
            frames.push(waiting[position..position + length].to_vec());
            position += length;
        } else {
            break;
        }
    }
    waiting.drain(..position);
    frames
}

/// One running coder.
pub struct Encoder {
    child: Child,
    input: SyncSender<Vec<u8>>,
    pub output: Receiver<Vec<u8>>,
}

impl Encoder {
    pub fn start(coding: Coding, channels: usize, kilobits: u32) -> Result<Self, String> {
        let (codec, format) = match coding {
            Coding::MpegLayerTwo => ("mp2", "mp2"),
            Coding::AdvancedAudio => ("aac", "adts"),
            Coding::DolbyDigital => ("ac3", "ac3"),
            Coding::Uncompressed => return Err("302m has no coder".into()),
        };
        let program = std::env::var("WBS_FFMPEG").unwrap_or_else(|_| "ffmpeg".into());
        let layout = match channels {
            1 => "mono",
            6 => "5.1",
            _ => "stereo",
        };
        // Not `-fflags nobuffer`: FFmpeg then throws away what it reads while it looks at the input (about a second of
        // AAC (Advanced Audio Coding)), which moves the sound of one stream against another.
        let mut child = Command::new(&program)
            .args(["-hide_banner", "-loglevel", "quiet", "-probesize", "32", "-analyzeduration", "0"])
            .args(["-f", "f32le", "-ar", "48000", "-ch_layout", layout, "-i", "pipe:0"])
            .args(["-c:a", codec, "-b:a", &format!("{kilobits}k"), "-flush_packets", "1", "-f", format])
            .args(if coding == Coding::MpegLayerTwo { &["-id3v2_version", "0", "-write_xing", "0"][..] } else { &[] })
            .arg("pipe:1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| format!("{program}: {error}"))?;
        let mut standard_input = child.stdin.take().ok_or("no input pipe")?;
        let mut standard_output = child.stdout.take().ok_or("no output pipe")?;
        let (input, waiting) = sync_channel::<Vec<u8>>(MOST_WAITING);
        std::thread::spawn(move || {
            for piece in waiting {
                if standard_input.write_all(&piece).is_err() {
                    break;
                }
            }
        });
        let (coded, output) = channel();
        std::thread::spawn(move || {
            let mut held = Vec::new();
            let mut piece = [0u8; 4096];
            while let Ok(length @ 1..) = standard_output.read(&mut piece) {
                held.extend_from_slice(&piece[..length]);
                for frame in split_frames(coding, kilobits, &mut held) {
                    if coded.send(frame).is_err() {
                        return;
                    }
                }
            }
        });
        Ok(Self { child, input, output })
    }

    /// Gives interleaved samples to the coder. False when it is too far behind or gone.
    pub fn push(&self, interleaved: &[f32]) -> bool {
        self.input.try_send(interleaved.iter().flat_map(|sample| sample.to_le_bytes()).collect()).is_ok()
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_are_cut_at_their_own_length() {
        let mut frame = vec![0x0b, 0x77];
        frame.resize(4 * 96, 1);
        let mut waiting = vec![9, 9];
        waiting.extend(&frame);
        waiting.extend(&frame[..10]);
        assert_eq!(split_frames(Coding::DolbyDigital, 96, &mut waiting), [frame.clone()]);
        assert_eq!(waiting.len(), 10);
    }
}
