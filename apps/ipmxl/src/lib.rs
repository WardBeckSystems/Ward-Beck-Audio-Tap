// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! ipMXL-67-30-gst: the Tap's GStreamer streamer.
//!
//!   ip-MX  IPMX (IP Media Experience, VSF TR-10)
//!   MXL    the Media eXchange Layer flows it reads and writes
//!   67     AES67           30  SMPTE ST 2110-30           gst  GStreamer
//!
//! GStreamer is optional. It runs as `gst-launch-1.0` child processes, so nothing links
//! to it and the build needs nothing extra. Without it every call says why, and the
//! native engines (apps/aes67, apps/receivers) carry on alone.
//!
//!   transmit  stdin S24BE ! rawaudioparse ! rtpL24pay ! udpsink         (GOOD)
//!             stdin RFC 4571 RTP ! rtpstreamdepay ! udpsink             (BAD / UGLY: the
//!             Tap makes and impairs the packets, GStreamer sends them)
//!   receive   udpsrc ! rtpjitterbuffer ! rtpL24depay ! audioconvert ! F32LE stdout
//!
//! Where it looks for gst-launch-1.0: WBS_GST_LAUNCH, then PATH, then the official
//! installers' folders (Windows GSTREAMER_1_0_ROOT_MSVC_X86_64 / C:\gstreamer, macOS
//! GStreamer.framework). GET /api/ipmxl says what was found and how to install it.

pub mod plugin;
pub use plugin::plug;

use serde_json::{json, Value};
use std::io::{BufRead, BufReader};
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use wbs_plugin::services::{GstPipe, GstRxParams, GstTxParams};

pub const NAME: &str = "ipMXL-67-30-gst";

/// Every element a pipeline here uses.
pub const ELEMENTS: [&str; 10] = [
    "fdsrc", "fdsink", "rawaudioparse", "audioconvert", "rtpL24pay", "rtpL24depay", "rtpL16depay", "rtpstreamdepay",
    "udpsink", "rtpjitterbuffer",
];

const EXE: &str = if cfg!(windows) { "gst-launch-1.0.exe" } else { "gst-launch-1.0" };
const INSPECT: &str = if cfg!(windows) { "gst-inspect-1.0.exe" } else { "gst-inspect-1.0" };

/// What the probe found.
#[derive(Clone, Debug, Default)]
pub struct Probe {
    pub launch: Option<PathBuf>,
    pub version: Option<String>,
    pub missing: Vec<String>,
    pub at: Option<Instant>,
}

impl Probe {
    pub fn ok(&self) -> bool {
        self.launch.is_some() && self.missing.is_empty()
    }
}

/// Folders the official installers use.
fn known_dirs() -> Vec<PathBuf> {
    let mut v = Vec::new();
    if cfg!(windows) {
        for k in ["GSTREAMER_1_0_ROOT_MSVC_X86_64", "GSTREAMER_1_0_ROOT_X86_64", "GSTREAMER_1_0_ROOT_MINGW_X86_64"] {
            if let Ok(r) = std::env::var(k) {
                v.push(Path::new(&r).join("bin"));
            }
        }
        v.push(PathBuf::from(r"C:\gstreamer\1.0\msvc_x86_64\bin"));
        v.push(PathBuf::from(r"C:\Program Files\gstreamer\1.0\msvc_x86_64\bin"));
    } else if cfg!(target_os = "macos") {
        v.push(PathBuf::from("/Library/Frameworks/GStreamer.framework/Versions/1.0/bin"));
        v.push(PathBuf::from("/opt/homebrew/bin"));
        v.push(PathBuf::from("/usr/local/bin"));
    }
    v
}

/// gst-launch-1.0: WBS_GST_LAUNCH, PATH, then the installers' folders.
pub fn find_launch() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("WBS_GST_LAUNCH") {
        let p = PathBuf::from(p.trim());
        return p.is_file().then_some(p);
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path).chain(known_dirs()).map(|d| d.join(EXE)).find(|p| p.is_file())
}

fn probe_now() -> Probe {
    let Some(launch) = find_launch() else {
        return Probe { missing: ELEMENTS.iter().map(|s| s.to_string()).collect(), at: Some(Instant::now()), ..Default::default() };
    };
    let t = Duration::from_secs(5);
    let l = launch.to_string_lossy().to_string();
    let version = wbs_common::run_cmd(&[&l, "--version"], t)
        .and_then(|o| o.lines().find(|x| x.starts_with("GStreamer ")).map(|x| x.trim_start_matches("GStreamer ").trim().to_string()));
    let inspect = launch.with_file_name(INSPECT).to_string_lossy().to_string();
    let missing = ELEMENTS
        .iter()
        .filter(|e| wbs_common::run_cmd_full(&[&inspect, e], t).map(|(_, code)| code != 0).unwrap_or(true))
        .map(|s| s.to_string())
        .collect::<Vec<_>>();
    let p = Probe { launch: Some(launch), version, missing, at: Some(Instant::now()) };
    if p.ok() {
        wbs_log::info("ipMXL", &format!("GStreamer {} at {}", p.version.as_deref().unwrap_or("?"), l));
    } else {
        wbs_log::warn("ipMXL", &format!("GStreamer at {l} lacks {}", p.missing.join(", ")));
    }
    p
}

/// The probe, re-run once a minute while GStreamer is missing (it may be installed meanwhile).
pub fn probe() -> Probe {
    static P: OnceLock<Mutex<Probe>> = OnceLock::new();
    let m = P.get_or_init(|| Mutex::new(Probe::default()));
    let mut p = m.lock().unwrap_or_else(|e| e.into_inner());
    let stale = match p.at {
        None => true,
        Some(at) => !p.ok() && at.elapsed() > Duration::from_secs(60),
    };
    if stale {
        let was = p.launch.is_some();
        *p = probe_now();
        if !was && p.launch.is_none() && p.at.is_some() {
            wbs_log::log_limited(
                wbs_log::Level::Info,
                "ipMXL",
                "no-gst",
                Duration::from_secs(3600),
                "GStreamer not found: ipMXL-67-30-gst streams wait for it, native AES67 carries on",
            );
        }
    }
    p.clone()
}

/// How to install GStreamer here.
pub fn install_hint() -> &'static str {
    if cfg!(windows) {
        "winget install --id gstreamerproject.gstreamer -e   (or the MSVC runtime installer from gstreamer.freedesktop.org)"
    } else if cfg!(target_os = "macos") {
        "brew install gstreamer   (or the runtime .pkg from gstreamer.freedesktop.org)"
    } else {
        "sudo apt install gstreamer1.0-tools gstreamer1.0-plugins-base gstreamer1.0-plugins-good"
    }
}

/// GET /api/ipmxl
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

/// Packet time in ns, rounded up: rtpL24pay counts floor(ptime × rate) frames, so 48
/// frames at 44.1 kHz (1.088435… ms) needs the next whole ns to get all 48.
pub fn ptime_ns(frames: usize, rate: u32) -> u64 {
    (frames as u64 * 1_000_000_000).div_ceil(rate.max(1) as u64)
}

/// The interface holding `host` (multicast-iface wants a name). Linux only; elsewhere
/// the system's default multicast route is used.
pub fn iface_of(host: Ipv4Addr) -> Option<String> {
    if host.is_loopback() {
        return Some(if cfg!(target_os = "linux") { "lo".into() } else { "lo0".into() });
    }
    if !cfg!(target_os = "linux") {
        return None;
    }
    let out = wbs_common::run_cmd(&["ip", "-o", "-4", "addr", "show"], Duration::from_secs(3))?;
    iface_in(&out, host)
}

/// From `ip -o -4 addr show`: "2: eth0    inet 10.0.0.5/24 brd … ".
pub fn iface_in(ip_o: &str, host: Ipv4Addr) -> Option<String> {
    let want = host.to_string();
    ip_o.lines().find_map(|l| {
        let w: Vec<&str> = l.split_whitespace().collect();
        let i = w.iter().position(|x| *x == "inet")?;
        if w.get(i + 1)?.split('/').next()? != want {
            return None;
        }
        Some(w.get(1)?.trim_end_matches(':').to_string())
    })
}

/// gst-launch-1.0 arguments for a transmitter.
pub fn tx_args(p: &GstTxParams, iface: Option<&str>) -> Vec<String> {
    let mut a: Vec<String> = vec!["-q".into(), "fdsrc".into(), "fd=0".into()];
    if p.rtp_stream {
        a.push("!".into());
        a.push(format!(
            "application/x-rtp-stream,media=audio,clock-rate={},encoding-name=L24,channels={},payload={}",
            p.sample_rate, p.channels, p.payload_type
        ));
        a.extend(["!".into(), "rtpstreamdepay".into()]);
    } else {
        let ns = ptime_ns(p.frames, p.sample_rate);
        a.push(format!("blocksize={}", p.frames * p.channels * 3));
        a.extend(
            [
                "!",
                "rawaudioparse",
                "use-sink-caps=false",
                "format=pcm",
                "pcm-format=s24be",
            ]
            .map(String::from),
        );
        a.push(format!("sample-rate={}", p.sample_rate));
        a.push(format!("num-channels={}", p.channels));
        a.extend(["!".into(), "rtpL24pay".into()]);
        a.push(format!("pt={}", p.payload_type));
        a.push(format!("min-ptime={ns}"));
        a.push(format!("max-ptime={ns}"));
        a.push("mtu=9000".into());
        a.push(format!("ssrc={}", p.ssrc));
        a.push(format!("seqnum-offset={}", p.seq));
        a.push(format!("timestamp-offset={}", p.timestamp));
        a.push("perfect-rtptime=true".into());
    }
    a.extend(["!".into(), "udpsink".into()]);
    a.push(format!("host={}", p.group));
    a.push(format!("port={}", p.port));
    a.push(format!("ttl-mc={}", p.ttl));
    a.push("auto-multicast=true".into());
    a.push("loop=true".into());
    a.push("qos-dscp=46".into());
    if let Some(i) = iface {
        a.push(format!("multicast-iface={i}"));
    }
    a.extend(["sync=false".into(), "async=false".into()]);
    a
}

/// gst-launch-1.0 arguments for a receiver.
pub fn rx_args(p: &GstRxParams, iface: Option<&str>) -> Vec<String> {
    let enc = if p.encoding.eq_ignore_ascii_case("L16") { "L16" } else { "L24" };
    let mut a: Vec<String> = vec!["-q".into(), "udpsrc".into()];
    a.push(format!("address={}", p.group));
    a.push(format!("port={}", p.port));
    a.push("auto-multicast=true".into());
    a.push("buffer-size=1048576".into());
    if let Some(i) = iface {
        a.push(format!("multicast-iface={i}"));
    }
    let pt = p.payload_type.map(|t| format!(",payload={t}")).unwrap_or_default();
    a.push(format!("caps=application/x-rtp,media=audio,clock-rate={},encoding-name={enc},channels={}{pt}", p.sample_rate, p.channels));
    a.extend(["!".into(), "rtpjitterbuffer".into()]);
    a.push(format!("latency={}", p.latency_ms.max(1)));
    a.extend(["!".into(), format!("rtp{enc}depay"), "!".into(), "audioconvert".into(), "!".into()]);
    a.push(format!("audio/x-raw,format=F32LE,layout=interleaved,rate={},channels={}", p.sample_rate, p.channels));
    a.extend(["!", "fdsink", "fd=1", "sync=false"].map(String::from));
    a
}

/// Kills and reaps the child when the pipe is dropped.
struct Reaper(Child, String);

impl Drop for Reaper {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
        wbs_log::info("ipMXL", &format!("{} ended", self.1));
    }
}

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
    // A receiver's udpsrc never ends by itself: on Linux the child dies with the Tap.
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
        std::thread::spawn(move || {
            for line in BufReader::new(err).lines().map_while(Result::ok) {
                let line = line.trim().to_string();
                // 9+ channels have no speaker positions: GStreamer says so once, harmlessly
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

pub fn tx(p: &GstTxParams) -> Result<GstPipe, String> {
    // the install profile's backstop: a Tap that may not transmit opens no sender (wbs_common::profile)
    if let Some(why) = wbs_common::profile::refuse_transmit() {
        return Err(why);
    }
    let iface = iface_of(p.host);
    spawn(&format!("TX {}", p.label), tx_args(p, iface.as_deref()), true)
}

pub fn rx(p: &GstRxParams) -> Result<GstPipe, String> {
    let iface = iface_of(wbs_net::host_v4());
    spawn(&format!("RX {}", p.label), rx_args(p, iface.as_deref()), false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn txp(rtp_stream: bool) -> GstTxParams {
        GstTxParams {
            label: "t".into(),
            group: Ipv4Addr::new(239, 69, 1, 101),
            port: 5004,
            ttl: 16,
            host: Ipv4Addr::new(10, 0, 0, 5),
            sample_rate: 44100,
            channels: 8,
            frames: 48,
            payload_type: 96,
            ssrc: 7,
            seq: 9,
            timestamp: 11,
            rtp_stream,
        }
    }

    #[test]
    fn ptime_rounds_up() {
        assert_eq!(ptime_ns(48, 48000), 1_000_000);
        assert_eq!(ptime_ns(6, 48000), 125_000);
        assert_eq!(ptime_ns(48, 44100), 1_088_436);
        assert_eq!(ptime_ns(96, 88200), 1_088_436);
        assert_eq!(ptime_ns(96, 96000), 1_000_000);
    }

    #[test]
    fn tx_pipelines() {
        let a = tx_args(&txp(false), Some("eth0")).join(" ");
        assert!(a.starts_with("-q fdsrc fd=0 blocksize=1152 ! rawaudioparse"), "{a}");
        for w in ["pcm-format=s24be", "sample-rate=44100", "num-channels=8", "rtpL24pay pt=96", "min-ptime=1088436",
            "ssrc=7", "seqnum-offset=9", "timestamp-offset=11", "udpsink host=239.69.1.101 port=5004 ttl-mc=16",
            "qos-dscp=46", "multicast-iface=eth0", "sync=false"] {
            assert!(a.contains(w), "{w} in {a}");
        }
        let s = tx_args(&txp(true), None).join(" ");
        assert!(s.contains("application/x-rtp-stream,media=audio,clock-rate=44100,encoding-name=L24,channels=8,payload=96 ! rtpstreamdepay ! udpsink"), "{s}");
        assert!(!s.contains("multicast-iface") && !s.contains("rtpL24pay"));
    }

    #[test]
    fn rx_pipeline() {
        let p = GstRxParams {
            label: "r".into(),
            group: Ipv4Addr::new(239, 1, 2, 3),
            port: 5004,
            sample_rate: 48000,
            channels: 2,
            encoding: "l16".into(),
            payload_type: Some(97),
            latency_ms: 5,
        };
        let a = rx_args(&p, None).join(" ");
        assert!(a.contains("encoding-name=L16,channels=2,payload=97 ! rtpjitterbuffer latency=5 ! rtpL16depay ! audioconvert"), "{a}");
        assert!(a.ends_with("format=F32LE,layout=interleaved,rate=48000,channels=2 ! fdsink fd=1 sync=false"), "{a}");
    }

    #[test]
    fn iface_lookup() {
        let o = "1: lo    inet 127.0.0.1/8 scope host lo\n2: enp3s0    inet 10.0.0.5/24 brd 10.0.0.255 scope global enp3s0\n";
        assert_eq!(iface_in(o, Ipv4Addr::new(10, 0, 0, 5)).as_deref(), Some("enp3s0"));
        assert_eq!(iface_in(o, Ipv4Addr::new(10, 0, 0, 6)), None);
    }
}
