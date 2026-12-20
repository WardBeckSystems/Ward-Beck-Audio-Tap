// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! macOS: the audio that the computer plays, by a Core Audio process tap (macOS 14.2 or later), as the same byte
//! stream that `parec` gives on Linux (interleaved s16le at 48 kHz, `channels` wide).
//!
//! Why: the MXL (Media eXchange Layer) edge bridge reads each OS (operating system) the same way, and the Tap's first promise is the system's own sound with no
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
//! Not yet tested on a Mac (XTM (Ward-Beck XTM console) issue XTM#7; the test is in Ward-Beck-Audio-Tap#31).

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
type Selector = *const c_void;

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
type InputOutputProcedure = extern "C" fn(
    AudioObjectId,
    *const c_void,
    *const AudioBufferList,
    *const c_void,
    *mut AudioBufferList,
    *const c_void,
    *mut c_void,
) -> OsStatus;

/// A four-character code as Core Audio writes it ('glob' and the like).
const fn fourcc(code: &[u8; 4]) -> u32 {
    ((code[0] as u32) << 24) | ((code[1] as u32) << 16) | ((code[2] as u32) << 8) | code[3] as u32
}

/// kAudioObjectSystemObject.
const SYSTEM_OBJECT: AudioObjectId = 1;
/// kAudioObjectPropertyScopeGlobal.
const SCOPE_GLOBAL: u32 = fourcc(b"glob");
/// kAudioHardwarePropertyTranslatePIDToProcessObject: a process identifier to its Core Audio process object.
const TRANSLATE_PROCESS_ID: u32 = fourcc(b"id2p");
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
        object: AudioObjectId,
        address: *const PropertyAddress,
        qualifier_size: u32,
        qualifier: *const c_void,
        size: *mut u32,
        data: *mut c_void,
    ) -> OsStatus;
    fn AudioHardwareCreateProcessTap(description: Id, tap: *mut AudioObjectId) -> OsStatus;
    fn AudioHardwareDestroyProcessTap(tap: AudioObjectId) -> OsStatus;
    fn AudioHardwareCreateAggregateDevice(description: *const c_void, device: *mut AudioObjectId) -> OsStatus;
    fn AudioHardwareDestroyAggregateDevice(device: AudioObjectId) -> OsStatus;
    fn AudioDeviceCreateIOProcID(device: AudioObjectId, procedure: InputOutputProcedure, client: *mut c_void, id: *mut *mut c_void) -> OsStatus;
    fn AudioDeviceDestroyIOProcID(device: AudioObjectId, id: *mut c_void) -> OsStatus;
    fn AudioDeviceStart(device: AudioObjectId, id: *mut c_void) -> OsStatus;
    fn AudioDeviceStop(device: AudioObjectId, id: *mut c_void) -> OsStatus;
}

// Foundation holds NSString, NSNumber, NSArray and NSDictionary (an NSDictionary is a CFDictionaryRef).
#[link(name = "Foundation", kind = "framework")]
extern "C" {}

#[link(name = "objc")]
extern "C" {
    fn objc_getClass(name: *const c_char) -> Id;
    fn sel_registerName(name: *const c_char) -> Selector;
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
fn selector(name: &CStr) -> Selector {
    // SAFETY: a lookup by a NUL-terminated name.
    unsafe { sel_registerName(name.as_ptr()) }
}

/// Sends a message with no argument that gives an object. Why: objc_msgSend must be called with the exact type.
unsafe fn send0(receiver: Id, message: &CStr) -> Id {
    let send: extern "C" fn(Id, Selector) -> Id = std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
    send(receiver, selector(message))
}

/// Sends a message with one object argument that gives an object.
unsafe fn send1(receiver: Id, message: &CStr, argument: Id) -> Id {
    let send: extern "C" fn(Id, Selector, Id) -> Id = std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
    send(receiver, selector(message), argument)
}

/// Gives an autoreleased NSString of `text`.
unsafe fn foundation_string(text: &str) -> Id {
    let null_terminated_text = std::ffi::CString::new(text).unwrap_or_default();
    let send: extern "C" fn(Id, Selector, *const c_char) -> Id = std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
    send(class(c"NSString"), selector(c"stringWithUTF8String:"), null_terminated_text.as_ptr())
}

/// Gives an autoreleased NSNumber of `value`.
unsafe fn foundation_number(value: u32) -> Id {
    let send: extern "C" fn(Id, Selector, u32) -> Id = std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
    send(class(c"NSNumber"), selector(c"numberWithUnsignedInt:"), value)
}

/// Gives an autoreleased NSArray of `items`.
unsafe fn foundation_array(items: &[Id]) -> Id {
    let send: extern "C" fn(Id, Selector, *const Id, usize) -> Id = std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
    send(class(c"NSArray"), selector(c"arrayWithObjects:count:"), items.as_ptr(), items.len())
}

/// Gives an autoreleased NSDictionary of `pairs` (string keys).
unsafe fn foundation_dictionary(pairs: &[(&str, Id)]) -> Id {
    let keys: Vec<Id> = pairs.iter().map(|(key, _)| foundation_string(key)).collect();
    let values: Vec<Id> = pairs.iter().map(|(_, value)| *value).collect();
    let send: extern "C" fn(Id, Selector, *const Id, *const Id, usize) -> Id =
        std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
    send(class(c"NSDictionary"), selector(c"dictionaryWithObjects:forKeys:count:"), values.as_ptr(), keys.as_ptr(), keys.len())
}

/// Gives the Rust string of an NSString.
unsafe fn rust_string(string_object: Id) -> String {
    if string_object.is_null() {
        return String::new();
    }
    let send: extern "C" fn(Id, Selector) -> *const c_char = std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
    let utf8_pointer = send(string_object, selector(c"UTF8String"));
    if utf8_pointer.is_null() {
        String::new()
    } else {
        CStr::from_ptr(utf8_pointer).to_string_lossy().into_owned()
    }
}

/// What the IOProc owns: the format, the converter and the sender. Why: Core Audio gives it back as the client pointer.
struct Feed {
    have: usize,
    interleaved: bool,
    converter: Mutex<Convert>,
    sender: SyncSender<Vec<u8>>,
}

/// The IOProc of the aggregate device: converts the input and sends it. Why: Core Audio calls it on its audio thread.
extern "C" fn input_output_procedure(
    _device: AudioObjectId,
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
    let buffers = unsafe {
        let list = &*input;
        std::slice::from_raw_parts(list.buffers.as_ptr(), list.count as usize)
    };
    let as_floats = |buffer: &AudioBuffer| -> &[f32] {
        if buffer.data.is_null() {
            return &[];
        }
        // SAFETY: the tap format is f32 (checked in open()), `bytes` long.
        unsafe { std::slice::from_raw_parts(buffer.data as *const f32, buffer.bytes as usize / 4) }
    };
    let mut frames: Vec<f32>;
    let data: &[f32] = if feed.interleaved || buffers.len() == 1 {
        buffers.first().map(as_floats).unwrap_or(&[])
    } else {
        // One buffer per channel: interleave them for the converter.
        let frame_count = buffers.iter().map(|buffer| as_floats(buffer).len()).min().unwrap_or(0);
        frames = vec![0.0; frame_count * feed.have];
        for (channel, buffer) in buffers.iter().take(feed.have).enumerate() {
            for (frame_index, sample) in as_floats(buffer)[..frame_count].iter().enumerate() {
                frames[frame_index * feed.have + channel] = *sample;
            }
        }
        &frames
    };
    // try_lock: the audio thread never waits.
    if let Ok(mut converter) = feed.converter.try_lock() {
        let mut out = Vec::with_capacity(data.len() * 2);
        converter.push(data, &mut out);
        let _ = feed.sender.try_send(out); // Full: the reader is late. Drop the data, and do not block Core Audio.
    }
    0
}

/// The capture as a reader: interleaved s16le, 48 kHz. The drop stops the device and removes the tap.
/// Why: the edge bridge reads it as it reads the stdout of parec.
pub struct ProcessTap {
    receiver: Receiver<Vec<u8>>,
    chunk: Vec<u8>,
    position: usize,
    channels: usize,
    tap: AudioObjectId,
    device: AudioObjectId,
    procedure_id: *mut c_void,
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
            if !self.procedure_id.is_null() {
                AudioDeviceStop(self.device, self.procedure_id);
                AudioDeviceDestroyIOProcID(self.device, self.procedure_id);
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
    /// Reads the next bytes. Gives silence each 2 seconds while nothing comes. Why: the meters must read silence, not stop.
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        while self.position >= self.chunk.len() {
            match self.receiver.recv_timeout(Duration::from_secs(2)) {
                Ok(received) => {
                    self.chunk = received;
                    self.position = 0;
                }
                Err(RecvTimeoutError::Timeout) => {
                    self.chunk = vec![0u8; (RATE as usize / 50) * 2 * self.channels];
                    self.position = 0;
                }
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(io::Error::new(io::ErrorKind::BrokenPipe, "process tap closed"))
                }
            }
        }
        let byte_count = out.len().min(self.chunk.len() - self.position);
        out[..byte_count].copy_from_slice(&self.chunk[self.position..self.position + byte_count]);
        self.position += byte_count;
        Ok(byte_count)
    }
}

/// Prints why there is no process tap, one time for each reason. Why: the edge bridge asks again each 500 milliseconds.
fn say(reason: &str) {
    static LAST: Mutex<String> = Mutex::new(String::new());
    let mut last = LAST.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if *last != reason {
        eprintln!("[PROCESS TAP] {reason}");
        *last = reason.to_string();
    }
}

/// Gives the Core Audio process object of the Tap itself, or 0 when it has none yet (it has played nothing).
/// Why: the tap excludes the Tap, so that what the Tap plays does not come back to its meters.
fn own_process_object() -> AudioObjectId {
    let address = PropertyAddress { selector: TRANSLATE_PROCESS_ID, scope: SCOPE_GLOBAL, element: 0 };
    let process_id: i32 = std::process::id() as i32;
    let mut process_object: AudioObjectId = 0;
    let mut size = std::mem::size_of::<AudioObjectId>() as u32;
    // SAFETY: the qualifier is a pid_t and the data an AudioObjectID, both with their sizes.
    unsafe {
        AudioObjectGetPropertyData(
            SYSTEM_OBJECT,
            &address,
            std::mem::size_of::<i32>() as u32,
            &process_id as *const i32 as *const c_void,
            &mut size,
            &mut process_object as *mut AudioObjectId as *mut c_void,
        );
    }
    process_object
}

/// Opens a process tap on what the computer plays. None (and the cause, in the log) when it cannot.
/// Why: the MXL edge bridge on macOS calls it for the meters.
pub fn open(channels: usize) -> Option<ProcessTap> {
    // SAFETY: the pool frees the autoreleased Foundation objects that build() makes on this thread.
    let pool = unsafe { objc_autoreleasePoolPush() };
    let built = build(channels.max(1));
    unsafe { objc_autoreleasePoolPop(pool) };
    match built {
        Ok(process_tap) => Some(process_tap),
        Err(reason) => {
            say(&reason);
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
    let (sender, receiver) = mpsc::sync_channel::<Vec<u8>>(64);
    // The ProcessTap frees what is made so far when a step fails (its drop skips the zero handles).
    let mut process_tap = ProcessTap {
        receiver,
        chunk: Vec::new(),
        position: 0,
        channels: want,
        tap: 0,
        device: 0,
        procedure_id: std::ptr::null_mut(),
        feed: std::ptr::null_mut(),
        name: String::new(),
    };
    // SAFETY: Objective-C messages with the argument types of the CATapDescription and Foundation headers; the C calls
    // with their documented types. Each handle goes into `process_tap`, whose drop frees it.
    unsafe {
        let me = own_process_object();
        let exclude = if me != 0 { foundation_array(&[foundation_number(me)]) } else { foundation_array(&[]) };
        let description = send1(send0(tap_class, c"alloc"), c"initStereoGlobalTapButExcludeProcesses:", exclude);
        if description.is_null() {
            return Err("CATapDescription did not initialise".into());
        }
        send1(description, c"setName:", foundation_string("Ward-Beck Audio Tap"));
        // Private: the tap is visible to the Tap only, not in the device list of other applications.
        let set_private: extern "C" fn(Id, Selector, bool) = std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
        set_private(description, selector(c"setPrivate:"), true);
        let uuid = rust_string(send0(send0(description, c"UUID"), c"UUIDString"));
        let status = AudioHardwareCreateProcessTap(description, &mut process_tap.tap);
        send0(description, c"release");
        if status != 0 || process_tap.tap == 0 {
            return Err(format!(
                "AudioHardwareCreateProcessTap failed ({status}): allow the Tap in System Settings > Privacy & Security > \
                 Screen & System Audio Recording"
            ));
        }

        let mut tap_format = StreamFormat::default();
        let mut size = std::mem::size_of::<StreamFormat>() as u32;
        let address = PropertyAddress { selector: TAP_FORMAT, scope: SCOPE_GLOBAL, element: 0 };
        let status = AudioObjectGetPropertyData(
            process_tap.tap,
            &address,
            0,
            std::ptr::null(),
            &mut size,
            &mut tap_format as *mut StreamFormat as *mut c_void,
        );
        if status != 0 {
            return Err(format!("the tap gave no format ({status})"));
        }
        if tap_format.format_id != LINEAR_PCM || tap_format.format_flags & FLAG_FLOAT == 0 || tap_format.bits_per_channel != 32 {
            return Err(format!(
                "tap format not handled (id {:#x}, flags {:#x}, {} bit)",
                tap_format.format_id, tap_format.format_flags, tap_format.bits_per_channel
            ));
        }
        let have = (tap_format.channels_per_frame as usize).max(1);
        let rate = if tap_format.sample_rate > 0.0 { tap_format.sample_rate } else { RATE as f64 };

        // The aggregate device: private, holds the tap only, starts it with itself. The keys are the
        // kAudioAggregateDevice*Key and kAudioSubTap*Key strings of AudioHardware.h.
        let aggregate_unique_identifier = format!("ca.wbsps.audio-tap.{}.{uuid}", std::process::id());
        let sub_tap = foundation_dictionary(&[("uid", foundation_string(&uuid)), ("drift", foundation_number(1))]);
        let aggregate = foundation_dictionary(&[
            ("uid", foundation_string(&aggregate_unique_identifier)),
            ("name", foundation_string("Ward-Beck Audio Tap")),
            ("private", foundation_number(1)),
            ("taps", foundation_array(&[sub_tap])),
            ("tapautostart", foundation_number(1)),
        ]);
        let status = AudioHardwareCreateAggregateDevice(aggregate as *const c_void, &mut process_tap.device);
        if status != 0 || process_tap.device == 0 {
            return Err(format!("AudioHardwareCreateAggregateDevice failed ({status})"));
        }

        process_tap.feed = Box::into_raw(Box::new(Feed {
            have,
            interleaved: tap_format.format_flags & FLAG_NON_INTERLEAVED == 0,
            converter: Mutex::new(Convert::new(want, have, rate)),
            sender,
        }));
        let status = AudioDeviceCreateIOProcID(process_tap.device, input_output_procedure, process_tap.feed as *mut c_void, &mut process_tap.procedure_id);
        if status != 0 || process_tap.procedure_id.is_null() {
            process_tap.procedure_id = std::ptr::null_mut();
            return Err(format!("AudioDeviceCreateIOProcID failed ({status})"));
        }
        let status = AudioDeviceStart(process_tap.device, process_tap.procedure_id);
        if status != 0 {
            return Err(format!("AudioDeviceStart failed ({status})"));
        }
        process_tap.name = format!("process tap (all apps but the Tap), {have} ch at {rate} Hz");
        eprintln!("[PROCESS TAP] {have} ch at {rate} Hz → {want} ch s16le at {RATE} Hz");
    }
    Ok(process_tap)
}
