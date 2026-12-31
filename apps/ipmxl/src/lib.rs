// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! ipMXL-67-30-gst: the Tap's GStreamer streamer (crate wbs-ipmxl).
//!
//! The name:
//! - ip-MX: IPMX (IP (Internet Protocol) Media Experience, VSF TR-10).
//! - MXL (Media eXchange Layer): the flows that it reads and writes.
//! - 67: AES67 (Audio Engineering Society standard 67). 30: SMPTE (Society of Motion Picture and Television Engineers) ST 2110-30. The ending -gst: GStreamer.
//!
//! Why: the Tap needs a GStreamer streamer for IPMX, MXL, AES67 and SMPTE ST 2110-30, to transmit and to receive.
//! The transmitters (apps/aes67) and the receivers (apps/receivers) use it beside their native engines.
//!
//! GStreamer is optional. It runs as `gst-launch-1.0` child processes, so nothing links to it and the build needs
//! nothing more. Without GStreamer, each call gives the reason, and the native engines continue alone.
//!
//! The pipelines:
//! - Transmit (GOOD): stdin S24BE ! rawaudioparse ! rtpL24pay ! udpsink.
//! - Transmit (BAD / UGLY): stdin RFC (Request for Comments) 4571 RTP (Real-time Transport Protocol) ! rtpstreamdepay ! udpsink. The Tap makes and impairs the packets,
//!   and GStreamer sends them.
//! - Receive: udpsrc ! rtpjitterbuffer ! rtpL24depay ! audioconvert ! F32LE stdout.
//!
//! The Tap looks for gst-launch-1.0 in this order: WBS_GST_LAUNCH, PATH, the folders of the official installers
//! (Windows GSTREAMER_1_0_ROOT_MSVC_X86_64 / C:\gstreamer, macOS GStreamer.framework). GET /api/ipmxl gives what
//! the Tap found and how to install GStreamer.
//!
//! This file holds the status and the child processes. Other files:
//! - probe.rs: the search for GStreamer and the probe of its elements.
//! - pipeline.rs: the gst-launch-1.0 arguments of the pipelines.
//! - plugin.rs: the plugin that connects the crate to the Tap host.

pub mod plugin;
pub use plugin::plug;
mod pipeline;
mod probe;
pub use pipeline::{interface_in_address_listing, interface_of_host, packet_time_nanoseconds, receive_arguments, transmit_arguments};
pub use probe::{find_launch, install_hint, probe, Probe};

use serde_json::{json, Value};
use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use wbs_plugin::services::{GstreamerPipe, GstreamerReceiveParameters, GstreamerTransmitParameters};

/// The name of the streamer. Why: the status and the logs show it.
pub const NAME: &str = "ipMXL-67-30-gst";

/// Every GStreamer element that a pipeline of this crate uses. Why: the probe checks that each one is installed.
pub const ELEMENTS: [&str; 10] = [
    "fdsrc", "fdsink", "rawaudioparse", "audioconvert", "rtpL24pay", "rtpL24depay", "rtpL16depay", "rtpstreamdepay",
    "udpsink", "rtpjitterbuffer",
];

/// Gives the answer of GET /api/ipmxl: available, the GStreamer found, the missing elements and the install hint.
/// Why: the face shows whether GStreamer streams can run, and how to install GStreamer.
pub fn status() -> Value {
    let probe_result = probe();
    json!({
        "engine": NAME,
        "available": probe_result.ok(),
        "gstreamer": {
            "launch": probe_result.launch.as_ref().map(|launch_path| launch_path.to_string_lossy().to_string()),
            "version": probe_result.version,
            "missing": probe_result.missing,
        },
        "install": (!probe_result.ok()).then_some(install_hint()),
    })
}
/// Kills and reaps the child process when the pipe is dropped.
/// Why: a stopped stream must not leave a gst-launch-1.0 process.
struct Reaper(Child, String);

impl Drop for Reaper {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
        wbs_log::information("ipMXL", &format!("{} ended", self.1));
    }
}

/// Starts gst-launch-1.0 with `arguments`. A transmitter (`transmitter` true) gets a stdin pipe; a receiver gets a stdout pipe.
/// A thread logs the stderr lines and keeps the last line. Gives an error when GStreamer or an element is missing.
///
/// Why: the transmitters and the receivers use the same start, logs and clean-up.
fn spawn(label: &str, arguments: Vec<String>, transmitter: bool) -> Result<GstreamerPipe, String> {
    let probe_result = probe();
    let Some(launch) = probe_result.launch.clone() else {
        return Err(format!("GStreamer not installed: {}", install_hint()));
    };
    if !probe_result.missing.is_empty() {
        return Err(format!("GStreamer lacks {}: {}", probe_result.missing.join(", "), install_hint()));
    }
    wbs_log::information("ipMXL", &format!("{label}: gst-launch-1.0 {}", arguments.join(" ")));
    let mut command = Command::new(&launch);
    command.args(&arguments).stderr(Stdio::piped());
    if transmitter {
        command.stdin(Stdio::piped()).stdout(Stdio::null());
    } else {
        command.stdin(Stdio::null()).stdout(Stdio::piped());
    }
    // A receiver's udpsrc never ends by itself. On Linux, the child stops when the Tap stops.
    #[cfg(target_os = "linux")]
    unsafe {
        use std::os::unix::process::CommandExt;
        command.pre_exec(|| {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
            Ok(())
        });
    }
    let mut child = command.spawn().map_err(|error| format!("gst-launch-1.0: {error}"))?;
    let process_id = child.id();
    let tail = Arc::new(Mutex::new(String::new()));
    if let Some(standard_error) = child.stderr.take() {
        let (tail, label) = (tail.clone(), label.to_string());
        wbs_common::spawn_named("ipmxl-stderr", move || {
            for line in BufReader::new(standard_error).lines().map_while(Result::ok) {
                let line = line.trim().to_string();
                // 9 or more channels have no speaker positions. GStreamer says so one time. It is not an error.
                if line.is_empty() || line.contains("Invalid channel positions") {
                    continue;
                }
                wbs_log::warn("ipMXL", &format!("{label}: {line}"));
                *tail.lock().unwrap_or_else(|error| error.into_inner()) = line;
            }
        });
    }
    let stdin = child.stdin.take().map(|pipe| Box::new(pipe) as Box<dyn std::io::Write + Send>);
    let stdout = child.stdout.take().map(|pipe| Box::new(pipe) as Box<dyn std::io::Read + Send>);
    Ok(GstreamerPipe { process_id, stdin, stdout, stderr_tail: tail, guard: Box::new(Reaper(child, label.to_string())) })
}

/// Starts a GStreamer transmitter. The install profile can refuse it.
///
/// Why: the transmitters (apps/aes67) call it through `services::Ipmxl`.
pub fn transmit(parameters: &GstreamerTransmitParameters) -> Result<GstreamerPipe, String> {
    // The last check of the install profile: a Tap that must not transmit opens no sender (wbs_common::profile).
    if let Some(why) = wbs_common::profile::refuse_transmit() {
        return Err(why);
    }
    if let Some(why) = wbs_net::SendGate::new(Some(parameters.host)).refusal(parameters.group.into()) {
        return Err(why);
    }
    let interface = interface_of_host(parameters.host);
    spawn(&format!("TX {}", parameters.label), transmit_arguments(parameters, interface.as_deref()), true)
}

/// Starts a GStreamer receiver on the interface of the host's IPv4 address.
///
/// Why: the receivers (apps/receivers) call it through `services::Ipmxl`.
pub fn receive(parameters: &GstreamerReceiveParameters) -> Result<GstreamerPipe, String> {
    // the pipeline joins by itself: the gate of the adapters is asked here
    let host = wbs_net::host_ip_version_4();
    if let Some(why) = wbs_net::SendGate::new(Some(host)).refusal(parameters.group.into()) {
        return Err(why);
    }
    let interface = interface_of_host(host);
    spawn(&format!("RX {}", parameters.label), receive_arguments(parameters, interface.as_deref()), false)
}
