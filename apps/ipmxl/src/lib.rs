// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! ipMXL-67-30-gst: the Tap's GStreamer streamer (crate wbs-ipmxl).
//!
//! The name:
//! - ip-MX: IPMX (IP Media Experience, VSF TR-10).
//! - MXL: the Media eXchange Layer flows that it reads and writes.
//! - 67: AES67. 30: SMPTE ST 2110-30. gst: GStreamer.
//!
//! Why: the Tap needs a GStreamer streamer for IPMX, MXL, AES67 and SMPTE ST 2110-30, to transmit and to receive.
//! The transmitters (apps/aes67) and the receivers (apps/receivers) use it beside their native engines.
//!
//! GStreamer is optional. It runs as `gst-launch-1.0` child processes, so nothing links to it and the build needs
//! nothing more. Without GStreamer, each call gives the reason, and the native engines continue alone.
//!
//! The pipelines:
//! - Transmit (GOOD): stdin S24BE ! rawaudioparse ! rtpL24pay ! udpsink.
//! - Transmit (BAD / UGLY): stdin RFC 4571 RTP ! rtpstreamdepay ! udpsink. The Tap makes and impairs the packets,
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
pub use pipeline::{iface_in, iface_of, ptime_ns, rx_args, tx_args};
pub use probe::{find_launch, install_hint, probe, Probe};

use serde_json::{json, Value};
use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use wbs_plugin::services::{GstPipe, GstRxParams, GstTxParams};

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
    let p = probe();
    json!({
        "engine": NAME,
        "available": p.ok(),
        "gstreamer": {
            "launch": p.launch.as_ref().map(|x| x.to_string_lossy().to_string()),
            "version": p.version,
            "missing": p.missing,
        },
        "install": (!p.ok()).then_some(install_hint()),
    })
}
/// Kills and reaps the child process when the pipe is dropped.
/// Why: a stopped stream must not leave a gst-launch-1.0 process.
struct Reaper(Child, String);

impl Drop for Reaper {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
        wbs_log::info("ipMXL", &format!("{} ended", self.1));
    }
}

/// Starts gst-launch-1.0 with `args`. A transmitter (`tx`) gets a stdin pipe; a receiver gets a stdout pipe.
/// A thread logs the stderr lines and keeps the last line. Gives an error when GStreamer or an element is missing.
///
/// Why: the transmitters and the receivers use the same start, logs and clean-up.
fn spawn(label: &str, args: Vec<String>, tx: bool) -> Result<GstPipe, String> {
    let p = probe();
    let Some(launch) = p.launch.clone() else {
        return Err(format!("GStreamer not installed: {}", install_hint()));
    };
    if !p.missing.is_empty() {
        return Err(format!("GStreamer lacks {}: {}", p.missing.join(", "), install_hint()));
    }
    wbs_log::info("ipMXL", &format!("{label}: gst-launch-1.0 {}", args.join(" ")));
    let mut cmd = Command::new(&launch);
    cmd.args(&args).stderr(Stdio::piped());
    if tx {
        cmd.stdin(Stdio::piped()).stdout(Stdio::null());
    } else {
        cmd.stdin(Stdio::null()).stdout(Stdio::piped());
    }
    // A receiver's udpsrc never ends by itself. On Linux, the child stops when the Tap stops.
    #[cfg(target_os = "linux")]
    unsafe {
        use std::os::unix::process::CommandExt;
        cmd.pre_exec(|| {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
            Ok(())
        });
    }
    let mut child = cmd.spawn().map_err(|e| format!("gst-launch-1.0: {e}"))?;
    let pid = child.id();
    let tail = Arc::new(Mutex::new(String::new()));
    if let Some(err) = child.stderr.take() {
        let (tail, label) = (tail.clone(), label.to_string());
        wbs_common::spawn_named("ipmxl-stderr", move || {
            for line in BufReader::new(err).lines().map_while(Result::ok) {
                let line = line.trim().to_string();
                // 9 or more channels have no speaker positions. GStreamer says so one time. It is not an error.
                if line.is_empty() || line.contains("Invalid channel positions") {
                    continue;
                }
                wbs_log::warn("ipMXL", &format!("{label}: {line}"));
                *tail.lock().unwrap_or_else(|e| e.into_inner()) = line;
            }
        });
    }
    let stdin = child.stdin.take().map(|s| Box::new(s) as Box<dyn std::io::Write + Send>);
    let stdout = child.stdout.take().map(|s| Box::new(s) as Box<dyn std::io::Read + Send>);
    Ok(GstPipe { pid, stdin, stdout, stderr_tail: tail, guard: Box::new(Reaper(child, label.to_string())) })
}

/// Starts a GStreamer transmitter. The install profile can refuse it.
///
/// Why: the transmitters (apps/aes67) call it through `services::Ipmxl`.
pub fn tx(p: &GstTxParams) -> Result<GstPipe, String> {
    // The last check of the install profile: a Tap that must not transmit opens no sender (wbs_common::profile).
    if let Some(why) = wbs_common::profile::refuse_transmit() {
        return Err(why);
    }
    let iface = iface_of(p.host);
    spawn(&format!("TX {}", p.label), tx_args(p, iface.as_deref()), true)
}

/// Starts a GStreamer receiver on the interface of the host's IPv4 address.
///
/// Why: the receivers (apps/receivers) call it through `services::Ipmxl`.
pub fn rx(p: &GstRxParams) -> Result<GstPipe, String> {
    let iface = iface_of(wbs_net::host_v4());
    spawn(&format!("RX {}", p.label), rx_args(p, iface.as_deref()), false)
}
