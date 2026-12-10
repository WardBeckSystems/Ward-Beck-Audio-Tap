// Copyright (c) 2016 Tony Kuzub. All rights reserved. Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). Distribution and reuse, in part or in any form, is strictly frowned upon; usage and permissions: 1@like.audio
//! Windows: what the computer plays, by WASAPI loopback, as the same byte stream `parec` gives on Linux
//! (interleaved s16le at 48 kHz, `channels` wide), so the MXL edge bridge reads either the same way.
//!
//! cpal opens an *input* stream on the default *output* device, which WASAPI serves as a loopback capture:
//! no driver, no virtual cable. The device's own format (usually f32, 44.1 or 48 kHz, 2 to 8 channels) is
//! converted here: its first `channels` channels (missing ones silent), resampled to 48 kHz when it isn't.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::io::{self, Read};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::sync::Arc;
use std::time::Duration;

pub const RATE: u32 = 48_000;

/// The capture as a reader: interleaved s16le, 48 kHz. Dropping it closes the stream.
pub struct Loopback {
    rx: Receiver<Vec<u8>>,
    chunk: Vec<u8>,
    pos: usize,
    stop: Arc<AtomicBool>,
    channels: usize,
    /// The device it taps, for the log.
    pub device: String,
}

impl Drop for Loopback {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

impl Read for Loopback {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        while self.pos >= self.chunk.len() {
            match self.rx.recv_timeout(Duration::from_secs(2)) {
                Ok(c) => {
                    self.chunk = c;
                    self.pos = 0;
                }
                // nothing playing: WASAPI loopback sends no packets at all, so the meters read silence
                Err(RecvTimeoutError::Timeout) => {
                    self.chunk = vec![0u8; (RATE as usize / 50) * 2 * self.channels];
                    self.pos = 0;
                }
                Err(RecvTimeoutError::Disconnected) => return Err(io::Error::new(io::ErrorKind::BrokenPipe, "loopback closed")),
            }
        }
        let n = out.len().min(self.chunk.len() - self.pos);
        out[..n].copy_from_slice(&self.chunk[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

/// Converts the device's frames to s16le at 48 kHz, `want` channels wide.
struct Convert {
    want: usize,
    have: usize,
    step: f64,
    phase: f64,
    last: Vec<f32>,
}

impl Convert {
    fn push(&mut self, data: &[f32], out: &mut Vec<u8>) {
        let have = self.have.max(1);
        for frame in data.chunks_exact(have) {
            // linear interpolation between the last frame and this one, as many 48 kHz frames as fall in between
            while self.phase < 1.0 {
                for c in 0..self.want {
                    let a = self.last.get(c).copied().unwrap_or(0.0);
                    let b = frame.get(c).copied().unwrap_or(0.0);
                    let v = a + (b - a) * self.phase as f32;
                    out.extend_from_slice(&((v.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
                }
                self.phase += self.step;
            }
            self.phase -= 1.0;
            self.last.clear();
            self.last.extend_from_slice(frame);
        }
    }
}

/// Opens the loopback of the default output device. None (and why, in the log) when there is none.
pub fn open(channels: usize) -> Option<Loopback> {
    let (tx, rx) = mpsc::sync_channel::<Vec<u8>>(64);
    let (ready_tx, ready_rx) = mpsc::channel::<Result<String, String>>();
    let stop = Arc::new(AtomicBool::new(false));
    let stop2 = stop.clone();
    let want = channels.max(1);
    // the stream lives on its own thread (cpal streams are not Send everywhere)
    std::thread::Builder::new()
        .name("wasapi-loopback".into())
        .spawn(move || run(want, tx, ready_tx, stop2))
        .ok()?;
    match ready_rx.recv_timeout(Duration::from_secs(5)) {
        Ok(Ok(device)) => Some(Loopback { rx, chunk: Vec::new(), pos: 0, stop, channels: want, device }),
        Ok(Err(e)) => {
            eprintln!("[LOOPBACK] {e}");
            None
        }
        Err(_) => {
            eprintln!("[LOOPBACK] the output device did not answer");
            stop.store(true, Ordering::Release);
            None
        }
    }
}

fn run(want: usize, tx: SyncSender<Vec<u8>>, ready: mpsc::Sender<Result<String, String>>, stop: Arc<AtomicBool>) {
    let host = cpal::default_host();
    let Some(device) = host.default_output_device() else {
        let _ = ready.send(Err("no output device to loop back".into()));
        return;
    };
    let name = device.name().unwrap_or_else(|_| "output".into());
    let config = match device.default_output_config() {
        Ok(c) => c,
        Err(e) => {
            let _ = ready.send(Err(format!("{name}: {e}")));
            return;
        }
    };
    let have = config.channels() as usize;
    let rate = config.sample_rate().0;
    let mut conv = Convert { want, have, step: rate as f64 / RATE as f64, phase: 0.0, last: vec![0.0; have] };
    let tx_f32 = tx.clone();
    let err = |e: cpal::StreamError| eprintln!("[LOOPBACK] {e}");
    let mut scratch: Vec<f32> = Vec::new();
    let stream = match config.sample_format() {
        cpal::SampleFormat::F32 => device.build_input_stream(
            &config.config(),
            move |data: &[f32], _: &cpal::InputCallbackInfo| {
                let mut out = Vec::with_capacity(data.len() / have.max(1) * want * 2 * 2);
                conv.push(data, &mut out);
                let _ = tx_f32.try_send(out); // full: the reader fell behind, drop rather than block WASAPI
            },
            err,
            None,
        ),
        cpal::SampleFormat::I16 => device.build_input_stream(
            &config.config(),
            move |data: &[i16], _: &cpal::InputCallbackInfo| {
                scratch.clear();
                scratch.extend(data.iter().map(|s| *s as f32 / 32768.0));
                let mut out = Vec::with_capacity(scratch.len() / have.max(1) * want * 2 * 2);
                conv.push(&scratch, &mut out);
                let _ = tx_f32.try_send(out);
            },
            err,
            None,
        ),
        f => {
            let _ = ready.send(Err(format!("{name}: sample format {f:?} not handled")));
            return;
        }
    };
    let stream = match stream {
        Ok(s) => s,
        Err(e) => {
            let _ = ready.send(Err(format!("{name}: loopback: {e}")));
            return;
        }
    };
    if let Err(e) = stream.play() {
        let _ = ready.send(Err(format!("{name}: {e}")));
        return;
    }
    eprintln!("[LOOPBACK] {name}: {have} ch at {rate} Hz → {want} ch s16le at {RATE} Hz");
    let _ = ready.send(Ok(name));
    drop(tx);
    while !stop.load(Ordering::Acquire) {
        std::thread::sleep(Duration::from_millis(200));
    }
    drop(stream);
}
