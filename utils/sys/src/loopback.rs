// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Windows: the audio that the computer plays, by WASAPI (Windows Audio Session Application Programming Interface) loopback, as the same byte stream that `parec` gives on
//! Linux (interleaved s16le at 48 kHz, `channels` wide).
//!
//! Why: the MXL (Media eXchange Layer) edge bridge reads both the same way. Why a separate file: the loopback capture is one job, and only
//! Windows builds it. lib.rs declares it.
//!
//! cpal opens an *input* stream on the default *output* device. WASAPI serves it as a loopback capture: no driver,
//! no virtual cable. The device format (usually f32, 44.1 or 48 kHz, 2 to 8 channels) goes through convert.rs.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::io::{self, Read};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

pub use crate::convert::RATE;
use crate::convert::Convert;

/// The capture as a reader: interleaved s16le, 48 kHz. The drop closes the stream.
/// Why: the edge bridge reads it as it reads the stdout of parec.
pub struct Loopback {
    receiver: Receiver<Vec<u8>>,
    chunk: Vec<u8>,
    position: usize,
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
    /// Reads the next bytes. Gives silence each 2 seconds while nothing plays. Why: the meters must read silence, not stop.
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        while self.position >= self.chunk.len() {
            match self.receiver.recv_timeout(Duration::from_secs(2)) {
                Ok(received) => {
                    self.chunk = received;
                    self.position = 0;
                }
                // Nothing plays: WASAPI loopback sends no packets, so the meters read silence.
                Err(RecvTimeoutError::Timeout) => {
                    self.chunk = vec![0u8; (RATE as usize / 50) * 2 * self.channels];
                    self.position = 0;
                }
                Err(RecvTimeoutError::Disconnected) => return Err(io::Error::new(io::ErrorKind::BrokenPipe, "loopback closed")),
            }
        }
        let byte_count = out.len().min(self.chunk.len() - self.position);
        out[..byte_count].copy_from_slice(&self.chunk[self.position..self.position + byte_count]);
        self.position += byte_count;
        Ok(byte_count)
    }
}

/// One open request for the cpal thread. Why: only that thread can touch cpal.
struct Request {
    want: usize,
    sender: SyncSender<Vec<u8>>,
    ready: mpsc::Sender<Result<String, String>>,
    stop: Arc<AtomicBool>,
}

/// Gives the channel to the one thread that touches cpal. The thread lives for the full process.
///
/// Why: cpal keeps its WASAPI device enumerator in a process-wide static, made on the first thread that asks. When
/// that thread ended, COM (Component Object Model) was uninitialised under it. The next open (the edge bridge tries again each 500 milliseconds) read a
/// dead object: STATUS_ACCESS_VIOLATION, and the Tap stopped one second after start on each machine without an
/// output device (the Windows CI (continuous integration) runner). Thus each open runs here, one at a time, and the thread never ends.
fn worker() -> Option<&'static mpsc::Sender<Request>> {
    static WORKER: OnceLock<Option<mpsc::Sender<Request>>> = OnceLock::new();
    WORKER.get_or_init(|| {
        let (request_sender, request_receiver) = mpsc::channel::<Request>();
        std::thread::Builder::new()
            .name("wasapi-loopback".into())
            .spawn(move || {
                for request in request_receiver {
                    run(request.want, request.sender, request.ready, request.stop);
                }
            })
            .ok()?;
        Some(request_sender)
    })
    .as_ref()
}

/// Prints why there is no loopback, one time for each reason. Why: the edge bridge asks again each 500 milliseconds.
fn say(reason: &str) {
    static LAST: Mutex<String> = Mutex::new(String::new());
    let mut last = LAST.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if *last != reason {
        eprintln!("[LOOPBACK] {reason}");
        *last = reason.to_string();
    }
}

/// Prints a stream error, at most one time in ten seconds for each text, with how many were left out. Why: WASAPI reports
/// each buffer underrun or overrun, and a busy machine printed dozens of the same line each second (a photo of a Windows
/// console, 2026-12-22).
fn say_stream_error(text: &str) {
    use std::time::Instant;
    static LAST: Mutex<Option<(String, Instant, u64)>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let now = Instant::now();
    match last.as_mut() {
        Some((previous, printed_at, left_out)) if previous == text && now.duration_since(*printed_at) < Duration::from_secs(10) => *left_out += 1,
        Some((previous, printed_at, left_out)) => {
            if *left_out > 0 && previous == text {
                eprintln!("[LOOPBACK] {text} ({left_out} more in the last 10 s)");
            } else {
                eprintln!("[LOOPBACK] {text}");
            }
            *previous = text.to_string();
            *printed_at = now;
            *left_out = 0;
        }
        None => {
            eprintln!("[LOOPBACK] {text}");
            *last = Some((text.to_string(), now, 0));
        }
    }
}

/// Opens the loopback of the default output device. None (and the cause, in the log) when there is none.
/// Why: the MXL edge bridge on Windows calls it for the meters.
pub fn open(channels: usize) -> Option<Loopback> {
    let (sender, receiver) = mpsc::sync_channel::<Vec<u8>>(64);
    let (ready_sender, ready_receiver) = mpsc::channel::<Result<String, String>>();
    let stop = Arc::new(AtomicBool::new(false));
    let want = channels.max(1);
    // The stream lives on the cpal thread, because cpal streams are not Send on all platforms.
    worker()?.send(Request { want, sender, ready: ready_sender, stop: stop.clone() }).ok()?;
    match ready_receiver.recv_timeout(Duration::from_secs(5)) {
        Ok(Ok(device)) => Some(Loopback { receiver, chunk: Vec::new(), position: 0, stop, channels: want, device }),
        Ok(Err(reason)) => {
            say(&reason);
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
fn run(want: usize, sender: SyncSender<Vec<u8>>, ready: mpsc::Sender<Result<String, String>>, stop: Arc<AtomicBool>) {
    let host = cpal::default_host();
    let Some(device) = host.default_output_device() else {
        let _ = ready.send(Err("no output device to loop back".into()));
        return;
    };
    // cpal 0.17+: the name is in the description (the XTM (Ward-Beck XTM console) issue XTM.WBSps.ca#91 moved the Tap to cpal 0.18).
    let name = device.description().map(|description| description.name().to_string()).unwrap_or_else(|_| "output".into());
    let device_configuration = match device.default_output_config() {
        Ok(configuration) => configuration,
        Err(configuration_error) => {
            let _ = ready.send(Err(format!("{name}: {configuration_error}")));
            return;
        }
    };
    let have = device_configuration.channels() as usize;
    let rate = device_configuration.sample_rate();
    let mut converter = Convert::new(want, have, rate as f64);
    let float_sender = sender.clone();
    let on_error = |stream_error: cpal::Error| say_stream_error(&stream_error.to_string());
    let mut scratch: Vec<f32> = Vec::new();
    let stream = match device_configuration.sample_format() {
        cpal::SampleFormat::F32 => device.build_input_stream(
            device_configuration.config(),
            move |data: &[f32], _: &cpal::InputCallbackInfo| {
                let mut out = Vec::with_capacity(data.len() / have.max(1) * want * 2 * 2);
                converter.push(data, &mut out);
                let _ = float_sender.try_send(out); // Full: the reader is late. Drop the data, and do not block WASAPI.
            },
            on_error,
            None,
        ),
        cpal::SampleFormat::I16 => device.build_input_stream(
            device_configuration.config(),
            move |data: &[i16], _: &cpal::InputCallbackInfo| {
                scratch.clear();
                scratch.extend(data.iter().map(|sample| *sample as f32 / 32768.0));
                let mut out = Vec::with_capacity(scratch.len() / have.max(1) * want * 2 * 2);
                converter.push(&scratch, &mut out);
                let _ = float_sender.try_send(out);
            },
            on_error,
            None,
        ),
        other_format => {
            let _ = ready.send(Err(format!("{name}: sample format {other_format:?} not handled")));
            return;
        }
    };
    let stream = match stream {
        Ok(built) => built,
        Err(build_error) => {
            let _ = ready.send(Err(format!("{name}: loopback: {build_error}")));
            return;
        }
    };
    if let Err(play_error) = stream.play() {
        let _ = ready.send(Err(format!("{name}: {play_error}")));
        return;
    }
    eprintln!("[LOOPBACK] {name}: {have} ch at {rate} Hz → {want} ch s16le at {RATE} Hz");
    let _ = ready.send(Ok(name));
    drop(sender);
    while !stop.load(Ordering::Acquire) {
        std::thread::sleep(Duration::from_millis(200));
    }
    drop(stream);
}
