// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! GET /api/adm/serial: the console as it stands now, said as one S-ADM (serial ADM (Audio Definition Model)) full frame,
//! ITU-R (International Telecommunication Union, Radiocommunication) BS.2125 around the elements of BS.2076.
//! Read only. It is a snapshot over HTTP (HyperText Transfer Protocol), not a metadata flow on a transport.
//!
//! What it says: every strip and every sub-group input that has a flow is one audioObject. Its audio is the flow
//! itself (the transportTrackFormat names the flow), so the console's level and routing are metadata:
//! - audioObject gain: what reaches MASTER (SENSITIVITY, fader, ON, SOLO, GCA (Group Control Amplifier), MASTER and
//!   SUB assigns, the sub-group's level and ON).
//! - position (Cartesian): X is the left / right balance of what reaches MASTER, Y is PUSH toward the listener, Z is
//!   PICK. PUSH away from the listener has nowhere to go: Y = 1 is already the front.
//!
//! Only declared things are written: no language, dialogue flag, performer or loudness, since nobody declares them.
//! So the frame does not claim the EBU (European Broadcasting Union) ADM Production Profile (which wants a dialogue
//! flag); it keeps to that profile's limits. Inserts (equaliser, compressor, INSERT point) and auxiliaries are not
//! described.
//!
//! The gain laws are those of the FADERS rack (its mix.rs and `Strip::coefficients_with_amplifier`), read here from
//! GET /api/faders, because the host names no module in its source.

use std::collections::BTreeMap;
use std::fmt::Write;
use std::sync::Mutex;
use std::time::Instant;

use serde_json::Value;
use wbs_plugin::Reply;

/// The most tracks, and so the most objects, of the Production Profile.
const MOST_TRACKS: usize = 128;
/// The most characters of a name in the Production Profile.
const MOST_NAME_CHARACTERS: usize = 128;
/// The bottom of a fader is off, decibels.
const FADER_OFF: f64 = -80.0;
/// The top of a fader, decibels.
const FADER_TOP: f64 = 15.0;
/// The first number of the identifiers of a strip and of a sub-group (custom definitions start at 0x1000).
const STRIP_NUMBERS: usize = 0x1000;
const GROUP_NUMBERS: usize = 0x2000;
/// The most channels of a sub-group input: the room between the numbers of two sub-groups.
const GROUP_CHANNEL_ROOM: usize = 64;

/// What one channel of a source puts on the two sides of MASTER (linear), and the side it is on when it puts nothing.
#[derive(Clone, Copy)]
struct Channel {
    to_left: f64,
    to_right: f64,
    resting_pan: f64,
}

impl Channel {
    /// The level that reaches MASTER.
    fn level(&self) -> f64 {
        self.to_left.hypot(self.to_right)
    }
    /// The balance, −1 left … +1 right: the constant-power pan law read backwards.
    fn pan(&self) -> f64 {
        if self.level() <= 0.0 {
            return self.resting_pan;
        }
        self.to_right.atan2(self.to_left) / std::f64::consts::FRAC_PI_4 - 1.0
    }
}

/// One strip or sub-group input that has a flow: one audioObject.
struct Source {
    /// The number of its identifiers; its channels take the numbers that follow.
    number: usize,
    name: String,
    flow: String,
    channels: Vec<Channel>,
    push: f64,
    pull: f64,
}

impl Source {
    /// The gain of the audioObject: its loudest channel. The channels carry only their share of it.
    fn gain(&self) -> f64 {
        self.channels.iter().map(Channel::level).fold(0.0, f64::max)
    }
}

fn number_of(value: &Value) -> f64 {
    value.as_f64().unwrap_or(0.0)
}

fn switched_on(value: &Value) -> bool {
    value.as_bool().unwrap_or(false)
}

/// The gain of a fader with its ON key.
fn fader_gain(owner: &Value) -> f64 {
    let decibels = number_of(&owner["level_db"]);
    if !switched_on(&owner["on"]) || decibels <= FADER_OFF {
        return 0.0;
    }
    10f64.powf(decibels.min(FADER_TOP) / 20.0)
}

/// The share of MASTER (left, right) of sub-group `group` for one unit on its input or its SUB bus.
fn group_to_masters(group: &Value) -> (f64, f64) {
    let gain = fader_gain(group);
    let assigned = |key: &str| if switched_on(&group[key]) { gain } else { 0.0 };
    (assigned("m1"), assigned("m2"))
}

/// The gain of the fader of `strip` as MASTER and the SUB buses hear it: ON, SOLO in place and the GCA master.
fn strip_bus_gain(faders: &Value, strip: &Value, any_solo: bool) -> f64 {
    if any_solo && !switched_on(&strip["solo"]) {
        return 0.0;
    }
    let amplifier_number = strip["gca"].as_u64().unwrap_or(0) as usize;
    let amplifier = amplifier_number.checked_sub(1).map(|index| fader_gain(&faders["gcas"][index]));
    fader_gain(strip) * amplifier.unwrap_or(1.0)
}

/// What each channel of a strip puts on MASTER: its own MASTER assigns, then each SUB through its sub-group (which
/// puts the SUB on both sides). A stereo strip sends its left channel to the odd SUBs and its right to the even.
fn strip_channels(faders: &Value, strip: &Value, any_solo: bool) -> Vec<Channel> {
    let stereo = switched_on(&strip["stereo"]);
    let pan = number_of(&strip["pan"]).clamp(-1.0, 1.0);
    let angle = (pan + 1.0) * std::f64::consts::FRAC_PI_4;
    let level = 10f64.powf(number_of(&strip["sens_db"]) / 20.0) * strip_bus_gain(faders, strip, any_solo);
    let shares = [angle.cos() * level, angle.sin() * level];
    let empty = Channel { to_left: 0.0, to_right: 0.0, resting_pan: pan };
    let mut channels = if stereo { vec![Channel { resting_pan: -1.0, ..empty }, Channel { resting_pan: 1.0, ..empty }] } else { vec![empty] };
    let right_channel = channels.len() - 1;
    if switched_on(&strip["m1"]) {
        channels[0].to_left += shares[0];
    }
    if switched_on(&strip["m2"]) {
        channels[right_channel].to_right += shares[1];
    }
    for (sub, assigned) in strip["subs"].as_array().into_iter().flatten().enumerate() {
        if !switched_on(assigned) {
            continue;
        }
        let channel = &mut channels[if sub % 2 == 0 { 0 } else { right_channel }];
        let (left, right) = group_to_masters(&faders["groups"][sub]);
        channel.to_left += shares[sub % 2] * left;
        channel.to_right += shares[sub % 2] * right;
    }
    channels
}

/// The fold to stereo of channel `channel` of an input `width` channels wide: (left, right).
fn fold_shares(width: usize, channel: usize) -> (f64, f64) {
    let minus_three_decibels = std::f64::consts::FRAC_1_SQRT_2;
    let side = if channel.is_multiple_of(2) { (1.0, 0.0) } else { (0.0, 1.0) };
    match (width, channel) {
        (1, _) => (1.0, 1.0),
        (2 | 3, 0 | 1) => side,
        (2 | 3, _) => (0.0, 0.0),
        (4..=6, 0 | 1) => side,
        (4 | 5, 2 | 3) => (side.0 * minus_three_decibels, side.1 * minus_three_decibels),
        (4 | 5, _) => (0.0, 0.0),
        // 5.1: the centre to both sides, no LFE (Low-Frequency Effects), the surrounds to their sides.
        (6, 2) => (minus_three_decibels, minus_three_decibels),
        (6, 3) => (0.0, 0.0),
        (6, _) => (side.0 * minus_three_decibels, side.1 * minus_three_decibels),
        _ => {
            let gain = 1.0 / (width as f64 / 2.0).sqrt();
            (side.0 * gain, side.1 * gain)
        }
    }
}

/// The label that was declared for the flow of `owner`, else the flow's own identifier.
fn name_of(owner: &Value, flow: &str) -> String {
    let label = owner["label"].as_str().filter(|label| !label.is_empty()).unwrap_or(flow);
    label.chars().take(MOST_NAME_CHARACTERS).collect()
}

fn strip_source(faders: &Value, strip: &Value, any_solo: bool) -> Option<Source> {
    let flow = strip["flow"].as_str().filter(|flow| !flow.is_empty())?;
    let number = STRIP_NUMBERS + (strip["ch"].as_u64()? as usize - 1) * 2;
    Some(Source { number, name: name_of(strip, flow), flow: flow.into(), channels: strip_channels(faders, strip, any_solo), push: number_of(&strip["push"]), pull: number_of(&strip["pull"]) })
}

/// The flow that is patched into a sub-group beside its SUB bus. A flow that is not open has no known width.
fn group_source(group: &Value) -> Option<Source> {
    let flow = group["flow"].as_str().filter(|flow| !flow.is_empty())?;
    let width = (group["channels"].as_u64()? as usize).min(GROUP_CHANNEL_ROOM);
    let (left, right) = group_to_masters(group);
    let channels: Vec<Channel> = (0..width)
        .map(|channel| {
            let (from_left, from_right) = fold_shares(width, channel);
            Channel { to_left: from_left * left, to_right: from_right * right, resting_pan: from_right.atan2(from_left) / std::f64::consts::FRAC_PI_4 - 1.0 }
        })
        .map(|channel| Channel { resting_pan: channel.resting_pan.clamp(-1.0, 1.0), ..channel })
        .collect();
    let number = GROUP_NUMBERS + (group["group"].as_u64()? as usize - 1) * GROUP_CHANNEL_ROOM;
    (!channels.is_empty()).then(|| Source { number, name: name_of(group, flow), flow: flow.into(), channels, push: 0.0, pull: 0.0 })
}

/// The sources of the console, within the Production Profile's track limit (the audible ones first), and how many
/// were left out.
fn sources(faders: &Value) -> (Vec<Source>, usize) {
    let strips = || faders["channels"].as_array().into_iter().flatten();
    let any_solo = strips().any(|strip| switched_on(&strip["solo"]));
    let groups = faders["groups"].as_array().into_iter().flatten().filter_map(group_source);
    let mut all: Vec<Source> = strips().filter_map(|strip| strip_source(faders, strip, any_solo)).chain(groups).collect();
    all.sort_by_key(|source| source.gain() <= 0.0);
    let (mut tracks, mut kept, mut left_out) = (0, Vec::new(), 0);
    for source in all {
        if tracks + source.channels.len() > MOST_TRACKS {
            left_out += 1;
            continue;
        }
        tracks += source.channels.len();
        kept.push(source);
    }
    kept.sort_by_key(|source| source.number);
    (kept, left_out)
}

/// Text made safe for XML (Extensible Markup Language): escaped, and without the characters that XML forbids.
fn escaped(text: &str) -> String {
    let allowed: String = text.chars().filter(|character| !character.is_control() && !matches!(character, '\u{fffe}' | '\u{ffff}')).collect();
    allowed.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// One transportTrackFormat for each flow: its tracks are the channels of the flow that the objects read.
fn transport(sources: &[Source]) -> String {
    let mut flows: BTreeMap<&str, BTreeMap<usize, Vec<usize>>> = BTreeMap::new();
    for source in sources {
        for channel in 0..source.channels.len() {
            flows.entry(&source.flow).or_default().entry(channel + 1).or_default().push(source.number + channel);
        }
    }
    let mut text = String::new();
    for (index, (flow, tracks)) in flows.iter().enumerate() {
        let identifiers: usize = tracks.values().map(Vec::len).sum();
        let _ = writeln!(text, r#"<transportTrackFormat transportID="TP_{:04X}" transportName="{}" numTracks="{}" numIDs="{identifiers}">"#, index + 1, escaped(flow), tracks.len());
        for (track, unique) in tracks {
            let references: String = unique.iter().map(|number| format!("<audioTrackUIDRef>ATU_{number:08X}</audioTrackUIDRef>")).collect();
            let _ = writeln!(text, r#"<audioTrack trackID="{track}" formatLabel="0001" formatDefinition="PCM">{references}</audioTrack>"#);
        }
        text.push_str("</transportTrackFormat>\n");
    }
    if flows.is_empty() {
        text.push_str("<transportTrackFormat transportID=\"TP_0001\" numTracks=\"0\" numIDs=\"0\"/>\n");
    }
    text
}

/// The audioChannelFormat and audioTrackUID of each channel of `source`, and the audioPackFormat and audioObject.
fn object_elements(text: &mut String, source: &Source) {
    let (name, number, gain) = (escaped(&source.name), source.number, source.gain());
    let pack = format!("AP_0003{number:04X}");
    let mut channel_references = String::new();
    let mut track_references = String::new();
    for (index, channel) in source.channels.iter().enumerate() {
        let (one, place) = (number + index, index + 1);
        let _ = writeln!(text, r#"<audioChannelFormat audioChannelFormatID="AC_0003{one:04X}" audioChannelFormatName="{name} {place}" typeLabel="0003" typeDefinition="Objects">"#);
        let _ = write!(text, r#"<audioBlockFormat audioBlockFormatID="AB_0003{one:04X}_00000001"><cartesian>1</cartesian>"#);
        let _ = write!(text, r#"<position coordinate="X">{:.5}</position><position coordinate="Y">{:.5}</position>"#, channel.pan(), 1.0 + source.push.clamp(-1.0, 0.0));
        if source.pull != 0.0 {
            let _ = write!(text, r#"<position coordinate="Z">{:.5}</position>"#, source.pull.clamp(-1.0, 1.0));
        }
        let share = if gain > 0.0 { channel.level() / gain } else { 1.0 };
        if (share - 1.0).abs() > 1e-6 {
            let _ = write!(text, "<gain>{share:.6}</gain>");
        }
        text.push_str("</audioBlockFormat>\n</audioChannelFormat>\n");
        let _ = writeln!(text, r#"<audioTrackUID UID="ATU_{one:08X}" sampleRate="48000"><audioChannelFormatIDRef>AC_0003{one:04X}</audioChannelFormatIDRef><audioPackFormatIDRef>{pack}</audioPackFormatIDRef></audioTrackUID>"#);
        let _ = write!(channel_references, "<audioChannelFormatIDRef>AC_0003{one:04X}</audioChannelFormatIDRef>");
        let _ = write!(track_references, "<audioTrackUIDRef>ATU_{one:08X}</audioTrackUIDRef>");
    }
    let _ = writeln!(text, r#"<audioPackFormat audioPackFormatID="{pack}" audioPackFormatName="{name}" typeLabel="0003" typeDefinition="Objects">{channel_references}</audioPackFormat>"#);
    let _ = writeln!(text, r#"<audioObject audioObjectID="AO_{number:04X}" audioObjectName="{name}"><audioPackFormatIDRef>{pack}</audioPackFormatIDRef>{track_references}<gain>{gain:.6}</gain></audioObject>"#);
}

/// The audioFormatExtended element: one programme and one content, named as the console names its MASTER output.
/// With no source there is nothing to declare, and it is empty (a programme must have a content).
fn format_extended(sources: &[Source]) -> String {
    let mut text = String::from("<audioFormatExtended version=\"ITU-R_BS.2076-3\">\n");
    if !sources.is_empty() {
        text.push_str("<audioProgramme audioProgrammeID=\"APR_1001\" audioProgrammeName=\"FADERS MASTER\"><audioContentIDRef>ACO_1001</audioContentIDRef></audioProgramme>\n");
        let references: String = sources.iter().map(|source| format!("<audioObjectIDRef>AO_{:04X}</audioObjectIDRef>", source.number)).collect();
        let _ = writeln!(text, r#"<audioContent audioContentID="ACO_1001" audioContentName="FADERS MASTER">{references}</audioContent>"#);
    }
    for source in sources {
        object_elements(&mut text, source);
    }
    text.push_str("</audioFormatExtended>\n");
    text
}

/// The frames so far: the number of the last one, what it said, and when that began.
struct Frames {
    count: u32,
    transport: String,
    format: String,
    started: Option<Instant>,
    changed_after: f64,
}

impl Frames {
    const fn new() -> Frames {
        Frames { count: 0, transport: String::new(), format: String::new(), started: None, changed_after: 0.0 }
    }

    /// The frame for the state `faders` (the answer of GET /api/faders). Its number and start change only when what
    /// it says changes.
    fn frame(&mut self, faders: &Value, now: Instant) -> String {
        let (sources, left_out) = sources(faders);
        let (transport, format) = (transport(&sources), format_extended(&sources));
        let started = *self.started.get_or_insert(now);
        if self.count == 0 || transport != self.transport || format != self.format {
            self.count = self.count.wrapping_add(1).max(1);
            self.changed_after = now.duration_since(started).as_secs_f64();
            (self.transport, self.format) = (transport, format);
        }
        let seconds = self.changed_after;
        let start = format!("{:02}:{:02}:{:08.5}", (seconds / 3600.0) as u64, (seconds / 60.0) as u64 % 60, seconds % 60.0);
        let note = if left_out == 0 { String::new() } else { format!("<!-- {left_out} sources left out: at most {MOST_TRACKS} tracks -->\n") };
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<frame version=\"ITU-R_BS.2125-1\">\n{note}<frameHeader>\n<frameFormat frameFormatID=\"FF_{:08X}\" start=\"{start}\" duration=\"00:00:00.02000\" type=\"full\" timeReference=\"total\"/>\n{}</frameHeader>\n{}</frame>\n",
            self.count, self.transport, self.format
        )
    }
}

static FRAMES: Mutex<Frames> = Mutex::new(Frames::new());

/// GET /api/adm/serial: 404 when this Tap has no FADERS rack to describe.
fn get() -> Reply {
    let faders = match crate::http::do_get("/api/faders", "") {
        Ok(Reply::Json(200, body) | Reply::Raw(200, _, body)) => serde_json::from_slice::<Value>(&body).ok(),
        _ => None,
    };
    let Some(faders) = faders else {
        return wbs_plugin::reply::json_error(404, "no FADERS rack answers");
    };
    let frame = FRAMES.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).frame(&faders, Instant::now());
    Reply::Raw(200, vec![("Content-Type".into(), "application/xml; charset=utf-8".into()), ("Cache-Control".into(), "no-store".into())], frame.into_bytes())
}

/// The GET routes that only the host that writes the journal answers (not a rack of a split Tap): the command
/// journal and the serial frame. Why here: http.rs has one branch for both.
pub fn or_journal(path: &str, query: &str, rack: bool) -> Option<Reply> {
    match path {
        "/api/journal" if !rack => Some(crate::journal::get(query)),
        "/api/adm/serial" if !rack => Some(get()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn strip(number: usize, flow: &str) -> Value {
        json!({"ch": number, "stereo": false, "flow": flow, "label": "", "sens_db": 0.0, "level_db": 0.0, "pan": 0.0, "push": 0.0, "pull": 0.0, "on": true, "solo": false, "m1": true, "m2": true, "subs": [false, false, false, false, false, false, false, false], "gca": 0})
    }

    fn console(strips: Vec<Value>) -> Value {
        let groups: Vec<Value> = (1..=8).map(|group| json!({"group": group, "flow": "", "label": "", "channels": 1, "level_db": 0.0, "on": true, "m1": true, "m2": true})).collect();
        let amplifiers: Vec<Value> = (1..=8).map(|number| json!({"gca": number, "level_db": 0.0, "on": true})).collect();
        json!({"channels": strips, "groups": groups, "gcas": amplifiers})
    }

    fn frame_of(faders: &Value) -> String {
        Frames::new().frame(faders, Instant::now())
    }

    /// The text of the first element `tag` under the element whose attribute `key` is `value`.
    fn child_text(frame: &str, key: &str, value: &str, tag: &str, coordinate: Option<&str>) -> Option<String> {
        let document = roxmltree::Document::parse(frame).expect("the frame is well formed XML");
        let owner = document.descendants().find(|node| node.attribute(key) == Some(value))?;
        let found = owner.descendants().find(|node| node.has_tag_name(tag) && coordinate.is_none_or(|wanted| node.attribute("coordinate") == Some(wanted)))?;
        found.text().map(str::to_string)
    }

    fn object_gain(frame: &str, number: &str) -> f64 {
        child_text(frame, "audioObjectID", &format!("AO_{number}"), "gain", None).unwrap().parse().unwrap()
    }

    fn position(frame: &str, channel: &str, coordinate: &str) -> Option<f64> {
        child_text(frame, "audioChannelFormatID", &format!("AC_0003{channel}"), "position", Some(coordinate)).map(|text| text.parse().unwrap())
    }

    #[test]
    fn fader_pan_push_and_pick_are_written() {
        let mut one = strip(1, "wbs-microphone");
        one["level_db"] = json!(-6.0);
        one["pan"] = json!(-0.5);
        one["push"] = json!(-0.25);
        one["pull"] = json!(0.75);
        one["label"] = json!("Booth <A> & \"B\"");
        let frame = frame_of(&console(vec![one, strip(2, "")]));
        assert!((object_gain(&frame, "1000") - 10f64.powf(-0.3)).abs() < 1e-5);
        assert_eq!([position(&frame, "1000", "X"), position(&frame, "1000", "Y"), position(&frame, "1000", "Z")], [Some(-0.5), Some(0.75), Some(0.75)]);
        let document = roxmltree::Document::parse(&frame).unwrap();
        let objects: Vec<_> = document.descendants().filter(|node| node.has_tag_name("audioObject")).collect();
        assert_eq!(objects.len(), 1, "a strip without a flow is not an object");
        assert_eq!(objects[0].attribute("audioObjectName"), Some("Booth <A> & \"B\""));
        let transport = document.descendants().find(|node| node.has_tag_name("transportTrackFormat")).unwrap();
        assert_eq!((transport.attribute("transportName"), transport.attribute("numTracks")), (Some("wbs-microphone"), Some("1")));
        for invented in ["audioContentLanguage", "audioProgrammeLanguage", "dialogue", "profile"] {
            assert!(!frame.contains(invented), "{invented} was never declared");
        }
    }

    #[test]
    fn off_solo_group_control_amplifier_and_assigns_change_the_gain() {
        let mut off = strip(1, "a");
        off["on"] = json!(false);
        let mut amplified = strip(2, "b");
        amplified["gca"] = json!(3);
        let mut left_only = strip(3, "c");
        left_only["m2"] = json!(false);
        let mut faders = console(vec![off, amplified, left_only]);
        faders["gcas"][2]["level_db"] = json!(-20.0);
        let frame = frame_of(&faders);
        assert_eq!(object_gain(&frame, "1000"), 0.0);
        assert!((object_gain(&frame, "1002") - 0.1).abs() < 1e-6);
        assert!((object_gain(&frame, "1004") - std::f64::consts::FRAC_1_SQRT_2).abs() < 1e-6);
        assert_eq!(position(&frame, "1004", "X"), Some(-1.0));
        faders["channels"][2]["solo"] = json!(true);
        let soloed = frame_of(&faders);
        assert_eq!(object_gain(&soloed, "1002"), 0.0);
        assert!(object_gain(&soloed, "1004") > 0.7);
    }

    #[test]
    fn a_strip_through_a_sub_group_follows_the_group() {
        let mut one = strip(1, "a");
        (one["m1"], one["m2"], one["subs"][0]) = (json!(false), json!(false), json!(true));
        let mut faders = console(vec![one]);
        faders["groups"][0]["level_db"] = json!(-20.0);
        let frame = frame_of(&faders);
        // The centre pan's left share goes to SUB 1, and the sub-group puts it on both sides.
        assert!((object_gain(&frame, "1000") - std::f64::consts::FRAC_1_SQRT_2 * 0.1 * std::f64::consts::SQRT_2).abs() < 1e-6);
        assert_eq!(position(&frame, "1000", "X"), Some(0.0));
    }

    #[test]
    fn a_stereo_strip_and_a_sub_group_input_have_a_channel_each_side() {
        let mut stereo = strip(1, "return");
        (stereo["stereo"], stereo["pan"]) = (json!(true), json!(1.0));
        let mut faders = console(vec![stereo]);
        faders["groups"][1]["flow"] = json!("premix");
        faders["groups"][1]["channels"] = json!(2);
        let frame = frame_of(&faders);
        // Balance hard right: the left channel is silent and keeps its side.
        assert_eq!([position(&frame, "1000", "X"), position(&frame, "1001", "X")], [Some(-1.0), Some(1.0)]);
        assert_eq!(child_text(&frame, "audioChannelFormatID", "AC_00031000", "gain", None).as_deref(), Some("0.000000"));
        assert_eq!([position(&frame, "2040", "X"), position(&frame, "2041", "X")], [Some(-1.0), Some(1.0)]);
        assert_eq!(object_gain(&frame, "2040"), 1.0);
    }

    #[test]
    fn frames_change_only_when_the_state_does() {
        let mut frames = Frames::new();
        let mut faders = console(vec![strip(1, "a")]);
        let start = Instant::now();
        let first = frames.frame(&faders, start);
        assert_eq!(first, frames.frame(&faders, start + std::time::Duration::from_secs(5)));
        faders["channels"][0]["level_db"] = json!(-10.0);
        let second = frames.frame(&faders, start + std::time::Duration::from_secs(65));
        assert!(first.contains("FF_00000001") && second.contains("FF_00000002") && second.contains("start=\"00:01:05.00000\""));
    }

    #[test]
    fn at_most_128_tracks_and_the_audible_ones_first() {
        let mut strips: Vec<Value> = (1..=128).map(|number| strip(number, "a")).collect();
        for one in &mut strips {
            one["stereo"] = json!(true);
        }
        for one in strips.iter_mut().take(64) {
            one["on"] = json!(false);
        }
        let frame = frame_of(&console(strips));
        let document = roxmltree::Document::parse(&frame).unwrap();
        assert_eq!(document.descendants().filter(|node| node.has_tag_name("audioTrackUID")).count(), 128);
        assert!(frame.contains("64 sources left out") && !frame.contains("AO_1000\"") && frame.contains("AO_1080\""));
    }

    #[test]
    fn an_empty_console_declares_nothing() {
        let frame = frame_of(&console(vec![strip(1, "")]));
        roxmltree::Document::parse(&frame).unwrap();
        assert!(!frame.contains("audioProgramme"));
    }

    /// Writes a frame to the file of SERIAL_ADM_SAMPLE, for a check with another reader (libadm).
    #[test]
    fn writes_a_sample_when_asked() {
        let Some(path) = std::env::var_os("SERIAL_ADM_SAMPLE") else { return };
        let mut stereo = strip(2, "return");
        (stereo["stereo"], stereo["pan"], stereo["pull"]) = (json!(true), json!(0.3), json!(0.5));
        let mut faders = console(vec![strip(1, "a"), stereo]);
        faders["groups"][0]["flow"] = json!("premix");
        faders["groups"][0]["channels"] = json!(6);
        std::fs::write(path, frame_of(&faders)).unwrap();
    }
}
