// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (1@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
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
use std::sync::{Arc, Mutex, OnceLock};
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

/// One open request for the cpal thread.
struct Req {
    want: usize,
    tx: SyncSender<Vec<u8>>,
    ready: mpsc::Sender<Result<String, String>>,
    stop: Arc<AtomicBool>,
}

/// The one thread that ever touches cpal, alive for the whole process. cpal keeps its WASAPI device enumerator in a
/// process-wide static made on the first thread that asks; when that thread ended, COM was uninitialised under it and
/// the next open (the edge bridge retries every 500 ms) read a dead object: STATUS_ACCESS_VIOLATION, the Tap gone a
/// second after start on any machine without an output device (the Windows CI runner). So every open runs here, one at
/// a time, and the thread never ends.
fn worker() -> Option<&'static mpsc::Sender<Req>> {
    static S: OnceLock<Option<mpsc::Sender<Req>>> = OnceLock::new();
    S.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<Req>();
        std::thread::Builder::new()
            .name("wasapi-loopback".into())
            .spawn(move || {
                for r in rx {
                    run(r.want, r.tx, r.ready, r.stop);
                }
            })
            .ok()?;
        Some(tx)
    })
    .as_ref()
}

/// Says why there is no loopback, once per reason (the edge bridge asks again every 500 ms).
fn say(e: &str) {
    static LAST: Mutex<String> = Mutex::new(String::new());
    let mut last = LAST.lock().unwrap_or_else(|p| p.into_inner());
    if *last != e {
        eprintln!("[LOOPBACK] {e}");
        *last = e.to_string();
    }
}

/// Opens the loopback of the default output device. None (and why, in the log) when there is none.
pub fn open(channels: usize) -> Option<Loopback> {
    let (tx, rx) = mpsc::sync_channel::<Vec<u8>>(64);
    let (ready_tx, ready_rx) = mpsc::channel::<Result<String, String>>();
    let stop = Arc::new(AtomicBool::new(false));
    let want = channels.max(1);
    // the stream lives on the cpal thread (cpal streams are not Send everywhere)
    worker()?.send(Req { want, tx, ready: ready_tx, stop: stop.clone() }).ok()?;
    match ready_rx.recv_timeout(Duration::from_secs(5)) {
        Ok(Ok(device)) => Some(Loopback { rx, chunk: Vec::new(), pos: 0, stop, channels: want, device }),
        Ok(Err(e)) => {
            say(&e);
            None
        }
        Err(_) => {
            say("the output device did not answer");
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
