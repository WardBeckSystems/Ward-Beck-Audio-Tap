// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Media files made ready to play: GStreamer child programs (`gst-launch-1.0`) decode them into the output format.
//!
//! Why: nothing links to GStreamer, and a decoder that fails cannot take the Tap with it. A decoder gives raw v210
//! pictures (timeline.rs) and raw 48 kilohertz stereo sound on its standard output, both counted from the start of the
//! file (`videorate` repeats the first picture back to the start, `audiomixer` puts silence before late sound), so that
//! picture and sound stay as the file has them.
//!
//! - The sound of a file is decoded whole into memory and measured for MATCH when the file is cued.
//! - The pictures of a playlist file are decoded ahead of the play, `PRELOAD_PICTURES` at most.
//! - The pictures of a loop player file are all held in memory, up to the loop player's limit.
//!
//! Used by: channel.rs (plays a `Clip`), player.rs (opens one).

use crate::timeline::{VideoFormat, SAMPLE_RATE};
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};
use wbs_fault_detectors::matched::{measure_stereo, Levels, Match, TARGET_LOUDNESS};

/// The pictures that are decoded ahead of the play.
const PRELOAD_PICTURES: usize = 30;
/// The pictures that must be ready before a file counts as cued (or the whole file, when it is shorter).
const READY_PICTURES: usize = 12;
/// The longest file that can be cued: its sound is held whole in memory.
pub const LONGEST_FILE_SECONDS: f64 = 3600.0;
/// The longest wait for the first pictures of a file.
const FIRST_PICTURES_WAIT: Duration = Duration::from_secs(30);

/// One picture, v210.
pub type Picture = Arc<Vec<u8>>;

/// A decoder child program; dropping it stops the program.
///
/// The kernel stops a child when the thread that started it ends (`wbs_sys::die_with_parent`), so a decoder is started
/// and dropped by the thread that reads it.
struct Decoder(Child);

impl Drop for Decoder {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The pictures of a clip.
enum Pictures {
    /// Decoded ahead of the play by a child program.
    Stream { receiver: Receiver<Picture>, waiting: Arc<AtomicUsize>, taken: u64, last: Picture },
    /// All in memory.
    Memory(Vec<Picture>),
    /// A file with no picture: black for as long as its sound.
    Black(Picture),
}

/// What a clip gives for one frame.
pub enum Fetch {
    Picture(Picture),
    /// The decoder is behind: the picture before is shown again.
    Late(Picture),
    /// The clip has no frame at this offset.
    End,
}

/// One file, ready to play.
pub struct Clip {
    pub name: String,
    /// The sound, interleaved stereo at 48 kilohertz; empty for a file with none.
    pub sound: Arc<Vec<f32>>,
    /// The loudness and the true peak that MATCH works with, or why there are none (silence, or a very short file).
    pub levels: Result<Levels, &'static str>,
    /// The length that the file says, for the countdown until the last picture is decoded.
    pub estimated_frames: u64,
    pictures: Pictures,
    /// The length in frames, when it is known.
    frames: Option<u64>,
}

impl Clip {
    /// Makes a clip of pictures and sound already in memory. Why: the loop player's clips, and the tests.
    pub fn in_memory(name: &str, pictures: Vec<Picture>, sound: Vec<f32>) -> Clip {
        let frames = pictures.len() as u64;
        let levels = measure(&sound);
        Clip { name: name.into(), sound: Arc::new(sound), levels, estimated_frames: frames, pictures: Pictures::Memory(pictures), frames: Some(frames) }
    }

    /// What MATCH does to this clip, or why it plays as it is.
    pub fn matched(&self) -> Result<Match, &'static str> {
        self.levels.map(|levels| levels.matched_to(TARGET_LOUDNESS))
    }

    /// The length in frames, once it is known.
    pub fn frames(&self) -> Option<u64> {
        self.frames
    }

    /// The pictures decoded and waiting to be shown.
    pub fn waiting_pictures(&self) -> usize {
        match &self.pictures {
            Pictures::Stream { waiting, .. } => waiting.load(Ordering::Relaxed),
            Pictures::Memory(pictures) => pictures.len(),
            Pictures::Black(_) => 0,
        }
    }

    /// True when the clip is held whole in memory, so that it can start again without a new decoder.
    pub fn can_rewind(&self) -> bool {
        !matches!(self.pictures, Pictures::Stream { .. })
    }

    /// Gives the picture of frame `offset` from the start of the clip. A stream is asked for rising offsets; offsets that
    /// were skipped (the player was late) are dropped, so that the picture stays with the sound.
    pub fn picture(&mut self, offset: u64) -> Fetch {
        if self.frames.is_some_and(|frames| offset >= frames) {
            return Fetch::End;
        }
        match &mut self.pictures {
            Pictures::Memory(pictures) => pictures.get(offset as usize).map_or(Fetch::End, |picture| Fetch::Picture(picture.clone())),
            Pictures::Black(picture) => Fetch::Picture(picture.clone()),
            Pictures::Stream { receiver, waiting, taken, last, .. } => {
                while *taken <= offset {
                    match receiver.try_recv() {
                        Ok(picture) => {
                            waiting.fetch_sub(1, Ordering::Relaxed);
                            *last = picture;
                            *taken += 1;
                        }
                        Err(TryRecvError::Empty) => return Fetch::Late(last.clone()),
                        Err(TryRecvError::Disconnected) => {
                            self.frames = Some(*taken);
                            return Fetch::End;
                        }
                    }
                }
                Fetch::Picture(last.clone())
            }
        }
    }
}

/// Measures `sound` as it plays.
fn measure(sound: &[f32]) -> Result<Levels, &'static str> {
    measure_stereo(sound.len() / 2, SAMPLE_RATE as u32, |place| f64::from(sound[place]))
}

/// The address of a file for GStreamer. Why: every byte but the plain ones is written as %XX, so that no file name can
/// say anything to `gst-launch-1.0`.
pub fn address_of(path: &Path) -> String {
    let mut address = String::from("file://");
    for &byte in path.as_os_str().as_encoded_bytes() {
        if byte.is_ascii_alphanumeric() || b"/-._~".contains(&byte) {
            address.push(byte as char);
        } else {
            address.push_str(&format!("%{byte:02X}"));
        }
    }
    address
}

/// A GStreamer program: the one that `variable` names (alone, when it is set), else `name` on the search path.
fn program(variable: &str, name: &str) -> Result<PathBuf, String> {
    let found = match std::env::var(variable) {
        Ok(path) => Some(PathBuf::from(path.trim())).filter(|path| path.is_file()),
        Err(_) => std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).map(|folder| folder.join(name)).find(|path| path.is_file()),
    };
    found.ok_or_else(|| format!("NO GSTREAMER ({name})"))
}

/// Opens a WAVE file that GStreamer does not play whole: RF64 or BW64 (the forms above 4 gigabytes), or more than 26
/// tracks. None for each other file, and at another rate than that of the player.
///
/// Why: GStreamer 1.24 stops after 2 gigabytes of an RF64 file, does not open BW64, and gives no stereo from 64 tracks.
fn long_wave(path: &Path) -> Option<wbs_wave::Wave<BufReader<File>>> {
    wbs_wave::open_file(path).ok().flatten().filter(|wave| u64::from(wave.sample_rate()) == SAMPLE_RATE)
}

/// Gives the first two tracks of `wave` as stereo, as the Cart Library does. One track goes to both sides.
fn sound_of_wave(mut wave: wbs_wave::Wave<BufReader<File>>) -> Result<Vec<f32>, String> {
    let channel_count = wave.channel_count();
    let mut sound = Vec::new();
    loop {
        let samples = wave.read().map_err(|error| error.to_string())?;
        if samples.is_empty() {
            return Ok(sound);
        }
        for frame in samples.chunks_exact(channel_count) {
            sound.extend([frame[0], frame[usize::from(channel_count > 1)]]);
        }
    }
}

/// The length that a file says, seconds (`gst-discoverer-1.0`).
fn said_seconds(path: &Path) -> Result<f64, String> {
    if let Some(wave) = long_wave(path) {
        return Ok(wave.seconds());
    }
    let output = Command::new(program("WBS_GST_DISCOVERER", "gst-discoverer-1.0")?).arg(address_of(path)).env("LC_ALL", "C").output().map_err(|error| error.to_string())?;
    seconds_in(&String::from_utf8_lossy(&output.stdout)).ok_or_else(|| "NOT A MEDIA FILE".to_string())
}

/// Reads "Duration: 0:00:04.500000000" out of the report of `gst-discoverer-1.0`.
fn seconds_in(report: &str) -> Option<f64> {
    let text = report.lines().find_map(|line| line.trim().strip_prefix("Duration: "))?;
    text.split(':').try_fold(0.0, |total, part| Some(total * 60.0 + part.trim().parse::<f64>().ok()?))
}

/// Starts `gst-launch-1.0` on `elements`, its standard output given back.
fn launch(elements: &[String]) -> Result<(Decoder, ChildStdout), String> {
    let mut command = Command::new(program("WBS_GST_LAUNCH", "gst-launch-1.0")?);
    command.arg("-q").args(elements).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    wbs_sys::die_with_parent(&mut command);
    let mut child = command.spawn().map_err(|error| format!("NOT STARTED: {error}"))?;
    let output = child.stdout.take().ok_or("no standard output")?;
    Ok((Decoder(child), output))
}

/// The elements that split `text` at the spaces.
fn words(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split_whitespace().map(String::from)
}

/// The `gst-launch-1.0` line that decodes the sound of a file.
fn sound_elements(path: &Path) -> Vec<String> {
    let mut elements = vec!["uridecodebin".to_string(), format!("uri={}", address_of(path)), "caps=audio/x-raw(ANY)".into(), "expose-all-streams=false".into()];
    elements.extend(words("! audioconvert ! audioresample ! audiomixer ! audio/x-raw,format=F32LE,rate=48000,channels=2,layout=interleaved ! fdsink fd=1 sync=false"));
    elements
}

/// The `gst-launch-1.0` line that decodes the pictures of a file into `format`. A picture of another shape gets black
/// borders, never a stretch.
fn picture_elements(path: &Path, format: VideoFormat) -> Vec<String> {
    let mut elements = vec!["uridecodebin".to_string(), format!("uri={}", address_of(path)), "caps=video/x-raw(ANY)".into(), "expose-all-streams=false".into()];
    elements.extend(words("! videoconvert ! deinterlace ! videoscale add-borders=true ! videorate"));
    elements.push("!".into());
    elements.push(format!(
        "video/x-raw,format=v210,width={},height={},framerate={}/{},pixel-aspect-ratio=1/1",
        format.width, format.height, format.rate_numerator, format.rate_denominator
    ));
    elements.extend(words("! fdsink fd=1 sync=false"));
    elements
}

/// Decodes the whole sound of a file. A file with no sound gives none.
fn sound_of(path: &Path) -> Result<Vec<f32>, String> {
    if let Some(wave) = long_wave(path) {
        return sound_of_wave(wave);
    }
    let (_decoder, output) = launch(&sound_elements(path))?;
    // two channels of 48000 samples of four bytes each second
    sound_in(output, LONGEST_FILE_SECONDS as u64 * 48_000 * 8)
}

/// Reads the sound that a decoder gives, at most `most_bytes`. Why: a file can say that it is short and decode to hours.
fn sound_in(output: impl Read, most_bytes: u64) -> Result<Vec<f32>, String> {
    let mut bytes = Vec::new();
    output.take(most_bytes + 1).read_to_end(&mut bytes).map_err(|error| error.to_string())?;
    if bytes.len() as u64 > most_bytes {
        return Err("LONGER THAN ONE HOUR".into());
    }
    Ok(bytes.chunks_exact(4).map(|sample| f32::from_le_bytes([sample[0], sample[1], sample[2], sample[3]])).collect())
}

/// Reads one picture of `size` bytes; none at the end of the decoder.
fn read_picture(output: &mut impl Read, size: usize) -> Option<Picture> {
    let mut picture = vec![0; size];
    output.read_exact(&mut picture).ok()?;
    Some(Arc::new(picture))
}

/// Opens a file for the playlist: its sound whole, its first pictures ready and the rest decoded ahead of the play.
pub fn open_stream(path: &Path, name: &str, format: VideoFormat) -> Result<Clip, String> {
    let (seconds, sound) = sound_and_length(path)?;
    let (sender, receiver) = sync_channel(PRELOAD_PICTURES);
    let waiting = Arc::new(AtomicUsize::new(0));
    let done = Arc::new(AtomicUsize::new(0));
    let (counted, finished, size) = (waiting.clone(), done.clone(), format.picture_bytes());
    let elements = picture_elements(path, format);
    // this thread starts the decoder and lives as long as it: a dropped clip closes the channel, and the thread ends
    std::thread::Builder::new()
        .name("player-pictures".into())
        .spawn(move || {
            match launch(&elements) {
                Ok((_decoder, mut output)) => {
                    while let Some(picture) = read_picture(&mut output, size) {
                        counted.fetch_add(1, Ordering::Relaxed);
                        // the clip was dropped: nobody waits for more pictures
                        if sender.send(picture).is_err() {
                            break;
                        }
                    }
                }
                Err(error) => wbs_log::warn("avplayer", &error),
            }
            finished.store(1, Ordering::Release);
        })
        .map_err(|error| error.to_string())?;
    let asked = Instant::now();
    while waiting.load(Ordering::Relaxed) < READY_PICTURES && done.load(Ordering::Acquire) == 0 {
        if asked.elapsed() > FIRST_PICTURES_WAIT {
            return Err("THE PICTURE DOES NOT DECODE".into());
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let black: Picture = Arc::new(format.black_picture());
    let levels = measure(&sound);
    let sound_frames = format.frames_holding(sound.len() as u64 / 2);
    let mut clip = Clip {
        name: name.into(),
        sound: Arc::new(sound),
        levels,
        estimated_frames: (seconds * format.rate_numerator as f64 / format.rate_denominator as f64).round() as u64,
        pictures: Pictures::Stream { receiver, waiting: waiting.clone(), taken: 0, last: black.clone() },
        frames: None,
    };
    if waiting.load(Ordering::Relaxed) == 0 {
        // no picture at all: a sound file
        if sound_frames == 0 {
            return Err("NO PICTURE AND NO SOUND".into());
        }
        clip.pictures = Pictures::Black(black);
        clip.frames = Some(sound_frames);
        clip.estimated_frames = sound_frames;
    }
    Ok(clip)
}

/// The length and the sound of a file, a file too long refused before it is decoded.
fn sound_and_length(path: &Path) -> Result<(f64, Vec<f32>), String> {
    let seconds = said_seconds(path)?;
    if seconds > LONGEST_FILE_SECONDS {
        return Err("LONGER THAN ONE HOUR".into());
    }
    Ok((seconds, sound_of(path)?))
}

/// Opens a file for the loop player: every picture and all the sound in memory, `limit_bytes` of pictures at most.
pub fn open_memory(path: &Path, name: &str, format: VideoFormat, limit_bytes: usize) -> Result<Clip, String> {
    let seconds = said_seconds(path)?;
    let too_long = || format!("TOO LONG FOR THE LOOP ({:.0} S AT MOST)", format.seconds((limit_bytes / format.picture_bytes()) as u64));
    // refuse from the length the file says, before anything is decoded
    if seconds * format.rate_numerator as f64 / format.rate_denominator as f64 * format.picture_bytes() as f64 > limit_bytes as f64 + format.picture_bytes() as f64 {
        return Err(too_long());
    }
    let sound = sound_of(path)?;
    let (_decoder, mut output) = launch(&picture_elements(path, format))?;
    let mut pictures = Vec::new();
    while let Some(picture) = read_picture(&mut output, format.picture_bytes()) {
        if (pictures.len() + 1) * format.picture_bytes() > limit_bytes {
            return Err(too_long());
        }
        pictures.push(picture);
    }
    if pictures.is_empty() {
        let black: Picture = Arc::new(format.black_picture());
        let frames = format.frames_holding(sound.len() as u64 / 2);
        if frames == 0 {
            return Err("NO PICTURE AND NO SOUND".into());
        }
        // one black picture shared by every frame
        pictures = vec![black; frames as usize];
    }
    Ok(Clip::in_memory(name, pictures, sound))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_name_cannot_speak_to_gstreamer() {
        let address = address_of(Path::new("/media/a b ! fakesink %\"é.mp4"));
        assert_eq!(address, "file:///media/a%20b%20%21%20fakesink%20%25%22%C3%A9.mp4");
    }

    #[test]
    fn a_sound_longer_than_the_limit_is_refused() {
        assert_eq!(sound_in(&1.0f32.to_le_bytes()[..], 4), Ok(vec![1.0]));
        assert!(sound_in(std::io::repeat(0), 1000).is_err());
    }

    #[test]
    fn the_length_is_read_from_the_report() {
        assert_eq!(seconds_in("Properties:\n  Duration: 0:01:04.500000000\n"), Some(64.5));
        assert_eq!(seconds_in("nothing"), None);
    }

    /// Writes an RF64 file of 64 tracks, 24 bits, 48 kHz: track 1 at a half, track 2 at minus a half, the rest silent.
    fn write_long_wave(path: &Path, frames: u64) {
        let mut frame = vec![0u8; 64 * 3];
        frame[..6].copy_from_slice(&[0, 0, 0x40, 0, 0, 0xC0]);
        let audio = frames * 192;
        let mut file = b"RF64\xFF\xFF\xFF\xFFWAVEds64".to_vec();
        file.extend(28u32.to_le_bytes());
        for size in [audio + 72, audio, frames] {
            file.extend(size.to_le_bytes());
        }
        file.extend([0; 4]);
        file.extend(b"fmt \x10\0\0\0\x01\0\x40\0");
        file.extend(48_000u32.to_le_bytes());
        file.extend((48_000u32 * 192).to_le_bytes());
        file.extend([192, 0, 24, 0]);
        file.extend(b"data\xFF\xFF\xFF\xFF");
        file.extend(frame.repeat(frames as usize));
        std::fs::write(path, file).unwrap();
    }

    #[test]
    fn a_wave_file_above_4_gigabytes_plays_without_gstreamer() {
        let path = std::env::temp_dir().join(format!("wbs-x-player-long-{}.wav", std::process::id()));
        write_long_wave(&path, 4800);
        let answer = sound_and_length(&path);
        std::fs::remove_file(&path).unwrap();
        let (seconds, sound) = answer.unwrap();
        assert_eq!((seconds, sound.len()), (0.1, 9600));
        assert!(sound.chunks_exact(2).all(|frame| frame == [0.5, -0.5]));
    }

    /// Reads the file that WBS_LONG_TAKE names (made by the ignored test of SPROCKETS), from its start to its end.
    #[test]
    #[ignore = "needs a recording above 4 gigabytes"]
    fn a_real_take_above_4_gigabytes_plays_to_its_end() {
        let path = PathBuf::from(std::env::var("WBS_LONG_TAKE").unwrap());
        let (seconds, sound) = sound_and_length(&path).unwrap();
        assert_eq!((seconds, sound.len()), (601.0, 601 * 48_000 * 2));
    }
}
