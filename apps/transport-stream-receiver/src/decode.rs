// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The audio decoder of one stream: an FFmpeg child, as the codec link runs its decoders in a child. The coded frames
//! go to its input; WAV (Waveform Audio File Format) with 32-bit floating-point samples at 48 kilohertz comes from its output, whose header names
//! the channel count. `WBS_FFMPEG` names another program.

use std::io::{Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, sync_channel, Receiver, SyncSender};

use wbs_transport_stream::AudioCoding;

/// The most access units that wait for the decoder. Why: a decoder that stands still must not fill the memory.
const MOST_WAITING: usize = 256;

/// The input format of FFmpeg for a coding. `None`: no decoder is needed (ST 302 is not coded).
pub fn format_of(coding: AudioCoding) -> Option<&'static str> {
    match coding {
        AudioCoding::Mpeg => Some("mp3"),
        AudioCoding::AacAdts => Some("aac"),
        AudioCoding::AacLatm => Some("loas"),
        AudioCoding::Ac3 => Some("ac3"),
        AudioCoding::EnhancedAc3 => Some("eac3"),
        AudioCoding::Pcm302m => None,
    }
}

/// Decoded audio: the channel count and interleaved samples at 48 kilohertz.
pub struct Block {
    pub channels: usize,
    pub samples: Vec<f32>,
}

/// One running decoder.
pub struct Decoder {
    child: Child,
    input: SyncSender<Vec<u8>>,
    pub output: Receiver<Block>,
}

impl Decoder {
    pub fn start(format: &str) -> Result<Self, String> {
        let program = std::env::var("WBS_FFMPEG").unwrap_or_else(|_| "ffmpeg".into());
        // Not `-fflags nobuffer`: FFmpeg then throws away what it reads while it looks at the input (about a second of
        // AAC (Advanced Audio Coding)), which moves the sound of one stream against another.
        let mut child = Command::new(&program)
            .args(["-hide_banner", "-loglevel", "quiet", "-probesize", "4096", "-analyzeduration", "0", "-f", format, "-i", "pipe:0"])
            .args(["-ar", "48000", "-c:a", "pcm_f32le", "-flush_packets", "1", "-f", "wav", "pipe:1"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| format!("{program}: {error}"))?;
        let mut standard_input = child.stdin.take().ok_or("no input pipe")?;
        let standard_output = child.stdout.take().ok_or("no output pipe")?;
        let (input, waiting) = sync_channel::<Vec<u8>>(MOST_WAITING);
        std::thread::spawn(move || {
            for unit in waiting {
                if standard_input.write_all(&unit).is_err() {
                    break;
                }
            }
        });
        let (decoded, output) = channel();
        std::thread::spawn(move || {
            let _ = read_wave(standard_output, |block| decoded.send(block).is_ok());
        });
        Ok(Self { child, input, output })
    }

    /// Gives a coded unit to the decoder. False when it is too far behind.
    pub fn push(&self, unit: Vec<u8>) -> bool {
        self.input.try_send(unit).is_ok()
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Reads a WAV stream of 32-bit floating-point samples and gives each piece to `take` until it says no.
fn read_wave(mut input: impl Read, mut take: impl FnMut(Block) -> bool) -> std::io::Result<()> {
    let mut four = [0u8; 4];
    let mut header = [0u8; 12];
    input.read_exact(&mut header)?;
    let mut channels = 0usize;
    loop {
        let mut name = [0u8; 4];
        input.read_exact(&mut name)?;
        input.read_exact(&mut four)?;
        if &name == b"data" {
            break;
        }
        let size = u32::from_le_bytes(four) as usize;
        let mut chunk = vec![0; (size + size % 2).min(1 << 16)];
        input.read_exact(&mut chunk)?;
        if &name == b"fmt " && chunk.len() >= 4 {
            channels = u16::from_le_bytes([chunk[2], chunk[3]]) as usize;
        }
    }
    if channels == 0 {
        return Ok(());
    }
    let mut waiting: Vec<u8> = Vec::new();
    let mut buffer = [0u8; 16_384];
    loop {
        let read = input.read(&mut buffer)?;
        if read == 0 {
            return Ok(());
        }
        waiting.extend_from_slice(&buffer[..read]);
        let whole = waiting.len() - waiting.len() % (4 * channels);
        if whole == 0 {
            continue;
        }
        let samples = waiting[..whole].chunks_exact(4).map(|bytes| f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])).collect();
        waiting.drain(..whole);
        if !take(Block { channels, samples }) {
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wave_stream_is_read_in_whole_frames() {
        let mut wave = b"RIFF\xff\xff\xff\xffWAVE".to_vec();
        wave.extend(b"fmt ");
        wave.extend(16u32.to_le_bytes());
        wave.extend([3, 0, 2, 0, 0x80, 0xbb, 0, 0, 0, 0, 0, 0, 8, 0, 32, 0]);
        wave.extend(b"data\xff\xff\xff\xff");
        for sample in [0.5f32, -0.5, 0.25] {
            wave.extend(sample.to_le_bytes());
        }
        let mut seen = Vec::new();
        read_wave(&wave[..], |block| {
            seen.push((block.channels, block.samples));
            true
        })
        .unwrap();
        assert_eq!(seen, [(2, vec![0.5, -0.5])]);
    }

    /// Lip-sync: the decoder gives every sample of what it is given, from the first one.
    #[test]
    #[ignore = "needs FFmpeg"]
    fn a_decoder_loses_no_samples_at_its_start() {
        for (coder, container, coding) in [("mp2", "mp2", AudioCoding::Mpeg), ("aac", "adts", AudioCoding::AacAdts), ("ac3", "ac3", AudioCoding::Ac3)] {
            let coded = Command::new("ffmpeg").args(["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", "sine=sample_rate=48000:duration=2", "-ac", "2", "-c:a", coder, "-f", container, "-"]).output().unwrap().stdout;
            let decoder = Decoder::start(format_of(coding).unwrap()).unwrap();
            for piece in coded.chunks(1024) {
                assert!(decoder.push(piece.to_vec()));
            }
            let mut frames = 0;
            while let Ok(block) = decoder.output.recv_timeout(std::time::Duration::from_secs(2)) {
                frames += block.samples.len() / block.channels;
                if frames >= 96_000 - 1536 {
                    break;
                }
            }
            // the last frame waits for the next one while the input is open
            assert!(frames >= 96_000 - 1536, "{coder}: {frames} samples of 96000");
        }
    }
}
