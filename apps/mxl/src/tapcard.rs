// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The TAP CARD: the 16 outputs of the ALSA sound card "wbs_tap" (REAPER, aplay …) as one 16-channel MXL flow,
//! `wbs-tap-card`, which every picker and the POOL MANAGER list as an input.
//!
//! Why: user, 2026-12-14: "i created these outputs to the tap from reaper those should show up in the venn inputs as
//! well". Before, the ALSA card played into the stereo "To Tap" bus: 16 outputs folded to two, in no flow.
//!
//! How: a 16-channel null sink `wbs_tap_card` (AUX0 … AUX15), and parec reads its monitor into the flow (Linux only).
//! linux/alsa/wbs-tap.asoundrc copies the raw 16 channels of the card there (linux/alsa/wbs-tap-card.sh) and plays them
//! into "To Tap" as before. The copy comes before PipeWire: its ALSA plugins lose the channels 9 … 16 or 3 … 16.

use super::*;

/// The flow id. Why: pickers and the XTM name it.
pub const FLOW_ID: &str = "wbs-tap-card";
/// The null sink of the card. Why: wbs-tap-card.sh names it.
pub const SINK: &str = "wbs_tap_card";
/// The channels of the card. Why: REAPER opens 16.
pub const CHANNELS: usize = 16;

fn aux_map() -> String {
    (0..CHANNELS).map(|i| format!("aux{i}")).collect::<Vec<_>>().join(",")
}

/// Makes the sink when it is missing. Why: the card must exist before an app opens it.
pub fn ensure_sink() {
    if cfg!(test) || !cfg!(target_os = "linux") {
        return;
    }
    let have = |what: &str, needle: &str| {
        Command::new("pactl").args(["list", "short", what]).output().map(|o| String::from_utf8_lossy(&o.stdout).contains(needle)).unwrap_or(false)
    };
    if !have("sinks", SINK) {
        let _ = Command::new("pactl")
            .args([
                "load-module".to_string(),
                "module-null-sink".to_string(),
                format!("sink_name={SINK}"),
                format!("channels={CHANNELS}"),
                format!("channel_map={}", aux_map()),
                "sink_properties='device.description=\"Ward-Beck TAP: TAP CARD 16 (ALSA wbs_tap)\" node.nick=\"TAP CARD 16\" priority.session=0 priority.driver=0'".to_string(),
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

impl Inner {
    /// Runs the TAP CARD: parec on the card's monitor, 16 channels, into the flow. Why: see the file.
    pub(crate) fn tap_card_worker(self: Arc<Self>, flow: Arc<MxlFlow>) {
        const QUANTUM: usize = 256;
        while self.running() {
            // The card first, also while the Tap sleeps: an app must be able to open it.
            ensure_sink();
            util::demand::wait_awake();
            if !self.running() {
                break;
            }
            ensure_sink();
            let child = Command::new("parec")
                .arg(format!("--device={SINK}.monitor"))
                .arg("--format=float32le")
                .arg("--rate=48000")
                .arg(format!("--channels={CHANNELS}"))
                .arg(format!("--channel-map={}", aux_map()))
                .arg("--latency-msec=40")
                // When the card goes, parec ends and starts again on the new one. Without this PipeWire moves it to the
                // default device, and the flow carries the wrong sound (found 2026-12-14).
                .arg("--property=node.dont-reconnect=true")
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn();
            if let Ok(mut child) = child {
                if let Some(mut out) = child.stdout.take() {
                    let mut buf = vec![0u8; QUANTUM * 4 * CHANNELS];
                    let mut chans = vec![vec![0.0f64; QUANTUM]; CHANNELS];
                    while self.running() && util::demand::awake() {
                        if out.read_exact(&mut buf).is_err() {
                            break;
                        }
                        for i in 0..QUANTUM {
                            for (c, v) in chans.iter_mut().enumerate() {
                                let o = (i * CHANNELS + c) * 4;
                                v[i] = f32::from_le_bytes([buf[o], buf[o + 1], buf[o + 2], buf[o + 3]]) as f64;
                            }
                        }
                        wbs_mxl::write_planar(&flow, &chans);
                    }
                }
                terminate(&child);
                let _ = child.wait();
            }
            std::thread::sleep(Duration::from_millis(1000));
        }
    }
}
