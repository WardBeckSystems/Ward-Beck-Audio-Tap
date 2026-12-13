// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! macOS: the audio that the computer plays, by a Core Audio process tap (macOS 14.2 or later), as the same byte
//! stream that `parec` gives on Linux (interleaved s16le at 48 kHz, `channels` wide).
//!
//! Why: the MXL edge bridge reads each OS the same way, and the Tap's first promise is the system's own sound with no
//! driver and no virtual device. Why a separate file: the process tap is one job, and only macOS builds it. lib.rs
//! declares it. It has the same contract as loopback.rs (Windows): `open(channels)` gives a `Read`, None when it
//! cannot open, and the drop closes it.
//!
//! How it works:
//! 1. A `CATapDescription` asks for a stereo mixdown of every process except the Tap itself (no feedback when the
//!    Tap plays). `AudioHardwareCreateProcessTap` makes the tap. The first time, macOS asks the user for permission
//!    to record system audio (System Settings > Privacy & Security > Screen & System Audio Recording).
//! 2. A private aggregate device holds the tap (`tapautostart`). Only an audio device can run an IOProc.
//! 3. The IOProc converts the f32 frames (convert.rs) and sends them to the reader by a bounded channel. When the
//!    reader is late, the IOProc drops the data and does not block the audio thread.
//!
//! The crate has no Objective-C or Core Audio dependency: this file declares the few C calls that it needs
//! (CoreAudio, CoreFoundation, libobjc). Why: no new crate in the lock file for one OS, and each call is in view.
//! Not yet tested on a Mac (XTM#7; the test is in Ward-Beck-Audio-Tap#31).

use crate::convert::{Convert, RATE};
use std::ffi::{c_char, c_void, CStr};
use std::io::{self, Read};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::sync::Mutex;
use std::time::Duration;

/// A Core Audio object id. Why: every Core Audio call names its object by one.
type AudioObjectId = u32;
/// A Core Audio result code (0 is success).
type OsStatus = i32;
/// An Objective-C object pointer.
type Id = *mut c_void;
/// An Objective-C selector.
type Sel = *const c_void;

/// The address of a Core Audio property. Why: AudioObjectGetPropertyData takes one.
#[repr(C)]
struct PropertyAddress {
    selector: u32,
    scope: u32,
    element: u32,
}

/// The format of the tap (AudioStreamBasicDescription). Why: the IOProc must know the rate and the layout.
#[repr(C)]
#[derive(Default)]
struct StreamFormat {
    sample_rate: f64,
    format_id: u32,
    format_flags: u32,
    bytes_per_packet: u32,
    frames_per_packet: u32,
    bytes_per_frame: u32,
    channels_per_frame: u32,
    bits_per_channel: u32,
    reserved: u32,
}

/// One buffer of an AudioBufferList.
#[repr(C)]
struct AudioBuffer {
    channels: u32,
    bytes: u32,
    data: *mut c_void,
}

/// An AudioBufferList: a count, then that many buffers. Why: the IOProc gets its input as one.
#[repr(C)]
struct AudioBufferList {
    count: u32,
    buffers: [AudioBuffer; 1],
}

/// The IOProc type of Core Audio. Why: AudioDeviceCreateIOProcID takes one.
type IoProc = extern "C" fn(
    AudioObjectId,
    *const c_void,
    *const AudioBufferList,
    *const c_void,
    *mut AudioBufferList,
    *const c_void,
    *mut c_void,
) -> OsStatus;

/// A four-character code as Core Audio writes it ('glob' and the like).
const fn fourcc(c: &[u8; 4]) -> u32 {
    ((c[0] as u32) << 24) | ((c[1] as u32) << 16) | ((c[2] as u32) << 8) | c[3] as u32
}

/// kAudioObjectSystemObject.
const SYSTEM_OBJECT: AudioObjectId = 1;
/// kAudioObjectPropertyScopeGlobal.
const SCOPE_GLOBAL: u32 = fourcc(b"glob");
/// kAudioHardwarePropertyTranslatePIDToProcessObject: a pid to its Core Audio process object.
const TRANSLATE_PID: u32 = fourcc(b"id2p");
/// kAudioTapPropertyFormat: the stream format of a tap.
const TAP_FORMAT: u32 = fourcc(b"tfmt");
/// kAudioFormatLinearPCM.
const LINEAR_PCM: u32 = fourcc(b"lpcm");
/// kAudioFormatFlagIsFloat.
const FLAG_FLOAT: u32 = 1;
/// kAudioFormatFlagIsNonInterleaved.
const FLAG_NON_INTERLEAVED: u32 = 1 << 5;

#[link(name = "CoreAudio", kind = "framework")]
extern "C" {
    fn AudioObjectGetPropertyData(
        obj: AudioObjectId,
        addr: *const PropertyAddress,
        qualifier_size: u32,
        qualifier: *const c_void,
        size: *mut u32,
        data: *mut c_void,
    ) -> OsStatus;
    fn AudioHardwareCreateProcessTap(desc: Id, tap: *mut AudioObjectId) -> OsStatus;
    fn AudioHardwareDestroyProcessTap(tap: AudioObjectId) -> OsStatus;
    fn AudioHardwareCreateAggregateDevice(desc: *const c_void, dev: *mut AudioObjectId) -> OsStatus;
    fn AudioHardwareDestroyAggregateDevice(dev: AudioObjectId) -> OsStatus;
    fn AudioDeviceCreateIOProcID(dev: AudioObjectId, proc_: IoProc, client: *mut c_void, id: *mut *mut c_void) -> OsStatus;
    fn AudioDeviceDestroyIOProcID(dev: AudioObjectId, id: *mut c_void) -> OsStatus;
    fn AudioDeviceStart(dev: AudioObjectId, id: *mut c_void) -> OsStatus;
    fn AudioDeviceStop(dev: AudioObjectId, id: *mut c_void) -> OsStatus;
}

// Foundation holds NSString, NSNumber, NSArray and NSDictionary (an NSDictionary is a CFDictionaryRef).
#[link(name = "Foundation", kind = "framework")]
extern "C" {}

#[link(name = "objc")]
extern "C" {
    fn objc_getClass(name: *const c_char) -> Id;
    fn sel_registerName(name: *const c_char) -> Sel;
    fn objc_msgSend();
    fn objc_autoreleasePoolPush() -> *mut c_void;
    fn objc_autoreleasePoolPop(pool: *mut c_void);
}

/// Gives the class `name`, or null when this macOS does not have it. Why: CATapDescription is new in 14.2.
fn class(name: &CStr) -> Id {
    // SAFETY: a lookup by a NUL-terminated name.
    unsafe { objc_getClass(name.as_ptr()) }
}

/// Gives the selector `name`.
fn sel(name: &CStr) -> Sel {
    // SAFETY: a lookup by a NUL-terminated name.
    unsafe { sel_registerName(name.as_ptr()) }
}

/// Sends a message with no argument that gives an object. Why: objc_msgSend must be called with the exact type.
unsafe fn send0(obj: Id, s: &CStr) -> Id {
    let f: extern "C" fn(Id, Sel) -> Id = std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
    f(obj, sel(s))
}

/// Sends a message with one object argument that gives an object.
unsafe fn send1(obj: Id, s: &CStr, a: Id) -> Id {
    let f: extern "C" fn(Id, Sel, Id) -> Id = std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
    f(obj, sel(s), a)
}

/// Gives an autoreleased NSString of `s`.
unsafe fn ns_string(s: &str) -> Id {
    let c = std::ffi::CString::new(s).unwrap_or_default();
    let f: extern "C" fn(Id, Sel, *const c_char) -> Id = std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
    f(class(c"NSString"), sel(c"stringWithUTF8String:"), c.as_ptr())
}

/// Gives an autoreleased NSNumber of `v`.
unsafe fn ns_u32(v: u32) -> Id {
    let f: extern "C" fn(Id, Sel, u32) -> Id = std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
    f(class(c"NSNumber"), sel(c"numberWithUnsignedInt:"), v)
}

/// Gives an autoreleased NSArray of `items`.
unsafe fn ns_array(items: &[Id]) -> Id {
    let f: extern "C" fn(Id, Sel, *const Id, usize) -> Id = std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
    f(class(c"NSArray"), sel(c"arrayWithObjects:count:"), items.as_ptr(), items.len())
}

/// Gives an autoreleased NSDictionary of `pairs` (string keys).
unsafe fn ns_dict(pairs: &[(&str, Id)]) -> Id {
    let keys: Vec<Id> = pairs.iter().map(|(k, _)| ns_string(k)).collect();
    let vals: Vec<Id> = pairs.iter().map(|(_, v)| *v).collect();
    let f: extern "C" fn(Id, Sel, *const Id, *const Id, usize) -> Id =
        std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
    f(class(c"NSDictionary"), sel(c"dictionaryWithObjects:forKeys:count:"), vals.as_ptr(), keys.as_ptr(), keys.len())
}

/// Gives the Rust string of an NSString.
unsafe fn rust_string(s: Id) -> String {
    if s.is_null() {
        return String::new();
    }
    let f: extern "C" fn(Id, Sel) -> *const c_char = std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
    let p = f(s, sel(c"UTF8String"));
    if p.is_null() {
        String::new()
    } else {
        CStr::from_ptr(p).to_string_lossy().into_owned()
    }
}

/// What the IOProc owns: the format, the converter and the sender. Why: Core Audio gives it back as the client pointer.
struct Feed {
    have: usize,
    interleaved: bool,
    conv: Mutex<Convert>,
    tx: SyncSender<Vec<u8>>,
}

/// The IOProc of the aggregate device: converts the input and sends it. Why: Core Audio calls it on its audio thread.
extern "C" fn io_proc(
    _dev: AudioObjectId,
    _now: *const c_void,
    input: *const AudioBufferList,
    _input_time: *const c_void,
    _output: *mut AudioBufferList,
    _output_time: *const c_void,
    client: *mut c_void,
) -> OsStatus {
    if input.is_null() || client.is_null() {
        return 0;
    }
    // SAFETY: `client` is the Feed that open() made, and it lives until after AudioDeviceStop in the drop.
    let feed = unsafe { &*(client as *const Feed) };
    // SAFETY: Core Audio gives `count` buffers after the count.
    let bufs = unsafe {
        let list = &*input;
        std::slice::from_raw_parts(list.buffers.as_ptr(), list.count as usize)
    };
    let as_f32 = |b: &AudioBuffer| -> &[f32] {
        if b.data.is_null() {
            return &[];
        }
        // SAFETY: the tap format is f32 (checked in open()), `bytes` long.
        unsafe { std::slice::from_raw_parts(b.data as *const f32, b.bytes as usize / 4) }
    };
    let mut frames: Vec<f32>;
    let data: &[f32] = if feed.interleaved || bufs.len() == 1 {
        bufs.first().map(as_f32).unwrap_or(&[])
    } else {
        // One buffer per channel: interleave them for the converter.
        let n = bufs.iter().map(|b| as_f32(b).len()).min().unwrap_or(0);
        frames = vec![0.0; n * feed.have];
        for (c, b) in bufs.iter().take(feed.have).enumerate() {
            for (i, v) in as_f32(b)[..n].iter().enumerate() {
                frames[i * feed.have + c] = *v;
            }
        }
        &frames
    };
    // try_lock: the audio thread never waits.
    if let Ok(mut conv) = feed.conv.try_lock() {
        let mut out = Vec::with_capacity(data.len() * 2);
        conv.push(data, &mut out);
        let _ = feed.tx.try_send(out); // Full: the reader is late. Drop the data, and do not block Core Audio.
    }
    0
}

/// The capture as a reader: interleaved s16le, 48 kHz. The drop stops the device and removes the tap.
/// Why: the edge bridge reads it as it reads the stdout of parec.
pub struct ProcessTap {
    rx: Receiver<Vec<u8>>,
    chunk: Vec<u8>,
    pos: usize,
    channels: usize,
    tap: AudioObjectId,
    device: AudioObjectId,
    proc_id: *mut c_void,
    feed: *mut Feed,
    /// What it captures, for the log.
    pub name: String,
}

// SAFETY: the raw pointers are Core Audio handles and the Feed, which the IOProc reads through Core Audio only; the
// reader moves to the edge bridge thread and the drop frees them there.
unsafe impl Send for ProcessTap {}

impl Drop for ProcessTap {
    /// Stops the device, then frees the IOProc, the aggregate device, the tap and the Feed, in that order.
    /// Why: the capture ends with the reader, and no Core Audio object stays behind.
    fn drop(&mut self) {
        // SAFETY: the handles are the ones open() made; after AudioDeviceStop the IOProc no longer runs.
        unsafe {
            if !self.proc_id.is_null() {
                AudioDeviceStop(self.device, self.proc_id);
                AudioDeviceDestroyIOProcID(self.device, self.proc_id);
            }
            if self.device != 0 {
                AudioHardwareDestroyAggregateDevice(self.device);
            }
            if self.tap != 0 {
                AudioHardwareDestroyProcessTap(self.tap);
            }
            if !self.feed.is_null() {
                drop(Box::from_raw(self.feed));
            }
        }
    }
}

impl Read for ProcessTap {
    /// Reads the next bytes. Gives silence each 2 s while nothing comes. Why: the meters must read silence, not stop.
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        while self.pos >= self.chunk.len() {
            match self.rx.recv_timeout(Duration::from_secs(2)) {
                Ok(c) => {
                    self.chunk = c;
                    self.pos = 0;
                }
                Err(RecvTimeoutError::Timeout) => {
                    self.chunk = vec![0u8; (RATE as usize / 50) * 2 * self.channels];
                    self.pos = 0;
                }
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(io::Error::new(io::ErrorKind::BrokenPipe, "process tap closed"))
                }
            }
        }
        let n = out.len().min(self.chunk.len() - self.pos);
        out[..n].copy_from_slice(&self.chunk[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

/// Prints why there is no process tap, one time for each reason. Why: the edge bridge asks again each 500 ms.
fn say(e: &str) {
    static LAST: Mutex<String> = Mutex::new(String::new());
    let mut last = LAST.lock().unwrap_or_else(|p| p.into_inner());
    if *last != e {
        eprintln!("[PROCESS TAP] {e}");
        *last = e.to_string();
    }
}

/// Gives the Core Audio process object of the Tap itself, or 0 when it has none yet (it has played nothing).
/// Why: the tap excludes the Tap, so that what the Tap plays does not come back to its meters.
fn own_process_object() -> AudioObjectId {
    let addr = PropertyAddress { selector: TRANSLATE_PID, scope: SCOPE_GLOBAL, element: 0 };
    let pid: i32 = std::process::id() as i32;
    let mut obj: AudioObjectId = 0;
    let mut size = std::mem::size_of::<AudioObjectId>() as u32;
    // SAFETY: the qualifier is a pid_t and the data an AudioObjectID, both with their sizes.
    unsafe {
        AudioObjectGetPropertyData(
            SYSTEM_OBJECT,
            &addr,
            std::mem::size_of::<i32>() as u32,
            &pid as *const i32 as *const c_void,
            &mut size,
            &mut obj as *mut AudioObjectId as *mut c_void,
        );
    }
    obj
}

/// Opens a process tap on what the computer plays. None (and the cause, in the log) when it cannot.
/// Why: the MXL edge bridge on macOS calls it for the meters.
pub fn open(channels: usize) -> Option<ProcessTap> {
    // SAFETY: the pool frees the autoreleased Foundation objects that build() makes on this thread.
    let pool = unsafe { objc_autoreleasePoolPush() };
    let r = build(channels.max(1));
    unsafe { objc_autoreleasePoolPop(pool) };
    match r {
        Ok(t) => Some(t),
        Err(e) => {
            say(&e);
            None
        }
    }
}

/// Makes the tap, the aggregate device and the IOProc, and starts the device. Why: the body of open().
fn build(want: usize) -> Result<ProcessTap, String> {
    let tap_class = class(c"CATapDescription");
    if tap_class.is_null() {
        return Err("no CATapDescription: the process tap needs macOS 14.2 or later".into());
    }
    let (tx, rx) = mpsc::sync_channel::<Vec<u8>>(64);
    // The ProcessTap frees what is made so far when a step fails (its drop skips the zero handles).
    let mut t = ProcessTap {
        rx,
        chunk: Vec::new(),
        pos: 0,
        channels: want,
        tap: 0,
        device: 0,
        proc_id: std::ptr::null_mut(),
        feed: std::ptr::null_mut(),
        name: String::new(),
    };
    // SAFETY: Objective-C messages with the argument types of the CATapDescription and Foundation headers; the C calls
    // with their documented types. Each handle goes into `t`, whose drop frees it.
    unsafe {
        let me = own_process_object();
        let exclude = if me != 0 { ns_array(&[ns_u32(me)]) } else { ns_array(&[]) };
        let desc = send1(send0(tap_class, c"alloc"), c"initStereoGlobalTapButExcludeProcesses:", exclude);
        if desc.is_null() {
            return Err("CATapDescription did not initialise".into());
        }
        send1(desc, c"setName:", ns_string("Ward-Beck Audio Tap"));
        // Private: the tap is visible to the Tap only, not in the device list of other applications.
        let set_private: extern "C" fn(Id, Sel, bool) = std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
        set_private(desc, sel(c"setPrivate:"), true);
        let uuid = rust_string(send0(send0(desc, c"UUID"), c"UUIDString"));
        let st = AudioHardwareCreateProcessTap(desc, &mut t.tap);
        send0(desc, c"release");
        if st != 0 || t.tap == 0 {
            return Err(format!(
                "AudioHardwareCreateProcessTap failed ({st}): allow the Tap in System Settings > Privacy & Security > \
                 Screen & System Audio Recording"
            ));
        }

        let mut fmt = StreamFormat::default();
        let mut size = std::mem::size_of::<StreamFormat>() as u32;
        let addr = PropertyAddress { selector: TAP_FORMAT, scope: SCOPE_GLOBAL, element: 0 };
        let st = AudioObjectGetPropertyData(
            t.tap,
            &addr,
            0,
            std::ptr::null(),
            &mut size,
            &mut fmt as *mut StreamFormat as *mut c_void,
        );
        if st != 0 {
            return Err(format!("the tap gave no format ({st})"));
        }
        if fmt.format_id != LINEAR_PCM || fmt.format_flags & FLAG_FLOAT == 0 || fmt.bits_per_channel != 32 {
            return Err(format!(
                "tap format not handled (id {:#x}, flags {:#x}, {} bit)",
                fmt.format_id, fmt.format_flags, fmt.bits_per_channel
            ));
        }
        let have = (fmt.channels_per_frame as usize).max(1);
        let rate = if fmt.sample_rate > 0.0 { fmt.sample_rate } else { RATE as f64 };

        // The aggregate device: private, holds the tap only, starts it with itself. The keys are the
        // kAudioAggregateDevice*Key and kAudioSubTap*Key strings of AudioHardware.h.
        let agg_uid = format!("ca.wbsps.audio-tap.{}.{uuid}", std::process::id());
        let sub_tap = ns_dict(&[("uid", ns_string(&uuid)), ("drift", ns_u32(1))]);
        let agg = ns_dict(&[
            ("uid", ns_string(&agg_uid)),
            ("name", ns_string("Ward-Beck Audio Tap")),
            ("private", ns_u32(1)),
            ("taps", ns_array(&[sub_tap])),
            ("tapautostart", ns_u32(1)),
        ]);
        let st = AudioHardwareCreateAggregateDevice(agg as *const c_void, &mut t.device);
        if st != 0 || t.device == 0 {
            return Err(format!("AudioHardwareCreateAggregateDevice failed ({st})"));
        }

        t.feed = Box::into_raw(Box::new(Feed {
            have,
            interleaved: fmt.format_flags & FLAG_NON_INTERLEAVED == 0,
            conv: Mutex::new(Convert::new(want, have, rate)),
            tx,
        }));
        let st = AudioDeviceCreateIOProcID(t.device, io_proc, t.feed as *mut c_void, &mut t.proc_id);
        if st != 0 || t.proc_id.is_null() {
            t.proc_id = std::ptr::null_mut();
            return Err(format!("AudioDeviceCreateIOProcID failed ({st})"));
        }
        let st = AudioDeviceStart(t.device, t.proc_id);
        if st != 0 {
            return Err(format!("AudioDeviceStart failed ({st})"));
        }
        t.name = format!("process tap (all apps but the Tap), {have} ch at {rate} Hz");
        eprintln!("[PROCESS TAP] {have} ch at {rate} Hz → {want} ch s16le at {RATE} Hz");
    }
    Ok(t)
}
