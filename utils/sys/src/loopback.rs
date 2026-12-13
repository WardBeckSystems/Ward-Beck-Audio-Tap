// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Windows: the audio that the computer plays, by WASAPI loopback, as the same byte stream that `parec` gives on
//! Linux (interleaved s16le at 48 kHz, `channels` wide).
//!
//! Why: the MXL edge bridge reads both the same way. Why a separate file: the loopback capture is one job, and only
//! Windows builds it. lib.rs declares it.
//!
//! cpal opens an *input* stream on the default *output* device. WASAPI serves it as a loopback capture: no driver,
//! no virtual cable. This file converts the format of the device (usually f32, 44.1 or 48 kHz, 2 to 8 channels):
//! it takes the first `channels` channels (missing ones are silent), and resamples to 48 kHz when necessary.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::io::{self, Read};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

/// The output sample rate, in Hz. Why: the edge bridge reads 48 kHz, as from parec.
pub const RATE: u32 = 48_000;

/// The capture as a reader: interleaved s16le, 48 kHz. The drop closes the stream.
/// Why: the edge bridge reads it as it reads the stdout of parec.
pub struct Loopback {
    rx: Receiver<Vec<u8>>,
    chunk: Vec<u8>,
    pos: usize,
    stop: Arc<AtomicBool>,
    channels: usize,
    /// The device that it captures, for the log.
    pub device: String,
}

impl Drop for Loopback {
    /// Stops the stream on the cpal thread. Why: the capture ends with the reader.
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

impl Read for Loopback {
    /// Reads the next bytes. Gives silence each 2 s while nothing plays. Why: the meters must read silence, not stop.
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        while self.pos >= self.chunk.len() {
            match self.rx.recv_timeout(Duration::from_secs(2)) {
                Ok(c) => {
                    self.chunk = c;
                    self.pos = 0;
                }
                // Nothing plays: WASAPI loopback sends no packets, so the meters read silence.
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

/// Converts the frames of the device to s16le at 48 kHz, `want` channels wide. Why: see the file comment.
struct Convert {
    want: usize,
    have: usize,
    step: f64,
    phase: f64,
    last: Vec<f32>,
}

impl Convert {
    /// Converts `data` (interleaved, `have` channels) and adds the bytes to `out`. Why: the stream callback calls it.
    fn push(&mut self, data: &[f32], out: &mut Vec<u8>) {
        let have = self.have.max(1);
        for frame in data.chunks_exact(have) {
            // Linear interpolation between the last frame and this frame, for each 48 kHz frame between them.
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

/// One open request for the cpal thread. Why: only that thread can touch cpal.
struct Req {
    want: usize,
    tx: SyncSender<Vec<u8>>,
    ready: mpsc::Sender<Result<String, String>>,
    stop: Arc<AtomicBool>,
}

/// Gives the channel to the one thread that touches cpal. The thread lives for the full process.
///
/// Why: cpal keeps its WASAPI device enumerator in a process-wide static, made on the first thread that asks. When
/// that thread ended, COM was uninitialised under it. The next open (the edge bridge tries again each 500 ms) read a
/// dead object: STATUS_ACCESS_VIOLATION, and the Tap stopped one second after start on each machine without an
/// output device (the Windows CI runner). Thus each open runs here, one at a time, and the thread never ends.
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

/// Prints why there is no loopback, one time for each reason. Why: the edge bridge asks again each 500 ms.
fn say(e: &str) {
    static LAST: Mutex<String> = Mutex::new(String::new());
    let mut last = LAST.lock().unwrap_or_else(|p| p.into_inner());
    if *last != e {
        eprintln!("[LOOPBACK] {e}");
        *last = e.to_string();
    }
}

/// Opens the loopback of the default output device. None (and the cause, in the log) when there is none.
/// Why: the MXL edge bridge on Windows calls it for the meters.
pub fn open(channels: usize) -> Option<Loopback> {
    let (tx, rx) = mpsc::sync_channel::<Vec<u8>>(64);
    let (ready_tx, ready_rx) = mpsc::channel::<Result<String, String>>();
    let stop = Arc::new(AtomicBool::new(false));
    let want = channels.max(1);
    // The stream lives on the cpal thread, because cpal streams are not Send on all platforms.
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

/// Opens the stream on the cpal thread, tells `ready` the result, and keeps the stream until `stop`.
/// Why: the body of each request on the cpal thread.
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
                let _ = tx_f32.try_send(out); // Full: the reader is late. Drop the data, and do not block WASAPI.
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
