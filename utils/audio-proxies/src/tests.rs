// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the proxies: recordings are written as SPROCKETS writes them, into a folder of the test.

use super::*;
use crate::cache::{checksum_text, peaks_name};
use crate::peaks::{Pair, HEADER_SIZE, LEVELS};
use crate::wave::{sample_value, Format, SampleFormat};
use opus_codec::{Channels, Decoder, SampleRate};
use sha2::{Digest, Sha256};
use std::io::Write;
use std::sync::atomic::AtomicU64;

const LONGEST: Duration = Duration::from_secs(120);

/// A folder that goes away at the end of its test, with a folder for recordings and one for the cache.
pub(crate) struct Place(pub(crate) PathBuf);

impl Place {
    pub(crate) fn new() -> Place {
        static NUMBER: AtomicU64 = AtomicU64::new(0);
        let folder = std::env::temp_dir().join(format!("wbs-audio-proxies-{}-{}", std::process::id(), NUMBER.fetch_add(1, Ordering::Relaxed)));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(folder.join("recordings")).unwrap();
        Place(folder)
    }

    pub(crate) fn take(&self, name: &str) -> PathBuf {
        self.0.join("recordings").join(name)
    }

    pub(crate) fn settings(&self) -> Settings {
        Settings { folder: self.0.join("cache/proxies"), size_limit: 1 << 40, free_space: 0, bit_rate: 64_000, expire_days: Some(365) }
    }

    pub(crate) fn proxies(&self) -> Proxies {
        Proxies::new(self.settings(), Box::new(|_| Vec::new()), all_free())
    }

    /// The folder of a recording in the cache.
    pub(crate) fn cached(&self, identifier: Uuid) -> PathBuf {
        let entries = std::fs::read_dir(self.settings().folder).unwrap().flatten();
        entries.map(|entry| entry.path()).find(|path| path.file_name().unwrap().to_string_lossy().starts_with(&identifier.to_string())).expect("a folder in the cache")
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A guard that knows of no hold.
pub(crate) fn all_free() -> Guard {
    Box::new(|identifiers| identifiers.iter().map(|identifier| (*identifier, Ok(()))).collect())
}

pub(crate) const STEREO: Format = Format { sample: SampleFormat::Integer24, channels: 2, sample_rate: 48_000 };

/// Gives bytes with no pattern, always the same ones for a seed. As floats they are within full scale.
pub(crate) fn noise(format: Format, frames: usize, mut seed: u32) -> Vec<u8> {
    let mut audio = Vec::with_capacity(frames * format.frame_size());
    for number in 0..frames * format.channels {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        // Louder and softer, so that the points are not all at full scale.
        let value = (seed as i32) >> (number / 700 % 20);
        match format.sample {
            SampleFormat::Float32 => audio.extend((value as f32 / 2_147_483_648.0).to_le_bytes()),
            _ => audio.extend(&value.to_le_bytes()[4 - format.sample.size()..]),
        }
    }
    audio
}

/// Gives a tone of `frequency` hertz at half of full scale, the same in each channel, as 24-bit samples.
fn tone(frequency: f64, frames: usize, channels: usize) -> Vec<u8> {
    (0..frames)
        .flat_map(|frame| {
            let value = ((frame as f64 * frequency * std::f64::consts::TAU / 48_000.0).sin() * 1_073_741_824.0) as i32;
            std::iter::repeat_n(value.to_le_bytes(), channels).flat_map(|bytes| bytes[1..].to_vec())
        })
        .collect()
}

/// Gives a WAVE file with the fields of SPROCKETS. No checksum: spaces, as in a file that is still written.
fn wave_file(format: Format, identifier: Uuid, checksum: Option<&str>, audio: &[u8]) -> Vec<u8> {
    let mut file = b"RIFF\0\0\0\0WAVEfmt \x28\0\0\0\xFE\xFF".to_vec();
    file.extend((format.channels as u16).to_le_bytes());
    file.extend(format.sample_rate.to_le_bytes());
    file.extend((format.sample_rate * format.frame_size() as u32).to_le_bytes());
    file.extend((format.frame_size() as u16).to_le_bytes());
    file.extend((format.sample.size() as u16 * 8).to_le_bytes());
    file.extend([22, 0, format.sample.size() as u8 * 8, 0, 0, 0, 0, 0, if format.sample == SampleFormat::Float32 { 3 } else { 1 }, 0]);
    file.extend([0, 0, 0, 0, 0x10, 0, 0x80, 0, 0, 0xAA, 0, 0x38, 0x9B, 0x71]);
    let mut xml = format!("<BWFXML><FILE_UID>{identifier}</FILE_UID><WARD_BECK><AUDIO_SHA256>{:64}</AUDIO_SHA256></WARD_BECK></BWFXML>", checksum.unwrap_or(""));
    xml.push_str(if xml.len() % 2 == 1 { " " } else { "" });
    file.extend(b"iXML");
    file.extend((xml.len() as u32).to_le_bytes());
    file.extend(xml.as_bytes());
    file.extend(b"data");
    file.extend((audio.len() as u32).to_le_bytes());
    file.extend(audio);
    file.extend(vec![0; audio.len() % 2]);
    file
}

/// Writes a finished recording and gives its UUID (Universally Unique Identifier).
pub(crate) fn record(path: &Path, format: Format, audio: &[u8]) -> Uuid {
    static NUMBER: AtomicU64 = AtomicU64::new(1);
    let identifier = Uuid::from_u64_pair(0x0192_0000_0000_7000, 0x8000_0000_0000_0000 | NUMBER.fetch_add(1, Ordering::Relaxed));
    write_take(path, format, identifier, audio);
    identifier
}

fn write_take(path: &Path, format: Format, identifier: Uuid, audio: &[u8]) {
    let checksum = checksum_text(Sha256::new_with_prefix(audio));
    std::fs::write(path, wave_file(format, identifier, Some(&checksum), audio)).unwrap();
}

/// Asks for the proxies of a file and waits for them.
pub(crate) fn made(proxies: &Proxies, path: &Path) -> Value {
    let Answer::Ready(state) = proxies.make(None, Some(path)) else { panic!("the recording was refused") };
    assert!(proxies.wait(LONGEST));
    proxies.state_of(state["uuid"].as_str().unwrap().parse().unwrap()).unwrap()
}

/// Waits for the work, then gives the content of an answer.
fn content(proxies: &Proxies, ask: impl Fn() -> Answer<Vec<u8>>) -> Vec<u8> {
    if let Answer::Ready(content) = ask() {
        return content;
    }
    assert!(proxies.wait(LONGEST));
    match ask() {
        Answer::Ready(content) => content,
        Answer::Waiting(state) | Answer::Failed(state) => panic!("not there: {state}"),
        Answer::NotFound => panic!("not found"),
        Answer::Wrong(reason) => panic!("{reason}"),
    }
}

/// Reads a peak file: the samples for each point, the channels, and the pairs with the channels in turn.
fn read_peaks(file: &[u8]) -> (u32, usize, Vec<Pair>) {
    let number = |at: usize| u32::from_le_bytes(file[at..at + 4].try_into().unwrap());
    assert_eq!((number(0), number(4)), (2, 0), "the version and the flags");
    let channels = number(20) as usize;
    let pairs: Vec<Pair> = file[HEADER_SIZE as usize..].chunks_exact(4).map(|bytes| (i16::from_le_bytes([bytes[0], bytes[1]]), i16::from_le_bytes([bytes[2], bytes[3]]))).collect();
    assert_eq!(pairs.len(), number(16) as usize * channels);
    (number(12), channels, pairs)
}

/// Finds the peaks in the plainest way: every sample of each point again, with no level made from another.
fn direct_peaks(format: Format, audio: &[u8], samples_per_point: u32) -> Vec<Pair> {
    let values: Vec<i32> = audio.chunks_exact(format.sample.size()).map(|bytes| sample_value(format.sample, bytes)).collect();
    let mut pairs = Vec::new();
    for group in values.chunks(samples_per_point as usize * format.channels) {
        for channel in 0..format.channels {
            let of_channel = || group.iter().skip(channel).step_by(format.channels).map(|value| f64::from(*value) / 65_536.0);
            pairs.push((of_channel().fold(f64::MAX, f64::min).floor() as i16, of_channel().fold(f64::MIN, f64::max).ceil().min(32_767.0) as i16));
        }
    }
    pairs
}

#[test]
fn the_peaks_are_those_of_a_direct_computation() {
    use SampleFormat::*;
    let place = Place::new();
    let proxies = place.proxies();
    let shapes = [(Integer24, 1, 200_001), (Integer24, 2, 150_000), (Integer16, 2, 65_536), (Integer32, 3, 65_537), (Float32, 6, 70_000), (Integer24, 16, 90_000), (Integer24, 64, 20_000), (Integer24, 2, 1), (Integer16, 1, 256), (Integer16, 1, 257)];
    for (number, (sample, channels, frames)) in shapes.into_iter().enumerate() {
        let format = Format { sample, channels, sample_rate: 48_000 };
        let audio = noise(format, frames, number as u32);
        let path = place.take(&format!("{number}.wav"));
        let identifier = record(&path, format, &audio);
        let state = made(&proxies, &path);
        assert_eq!(state["state"], "ready", "{state}");
        assert_eq!((&state["frames"], &state["channels"]), (&json!(frames), &json!(channels)));
        for level in LEVELS {
            let (samples_per_point, stored_channels, pairs) = read_peaks(&content(&proxies, || proxies.peaks(identifier, Some(level), 0, None)));
            assert_eq!((samples_per_point, stored_channels), (level, channels));
            assert!(pairs == direct_peaks(format, &audio, level), "{sample:?}, {channels} channels, {frames} frames, {level} samples for each point");
        }
    }
}

#[test]
fn full_scale_silence_and_the_smallest_sample_are_rounded_outward() {
    let place = Place::new();
    let proxies = place.proxies();
    let format = Format { channels: 1, ..STEREO };
    let mut audio = vec![0u8; 3 * 256 * 3];
    audio[..6].copy_from_slice(&[0xFF, 0xFF, 0x7F, 0, 0, 0x80]);
    audio[768] = 1;
    let path = place.take("edges.wav");
    let identifier = record(&path, format, &audio);
    made(&proxies, &path);
    assert_eq!(read_peaks(&content(&proxies, || proxies.peaks(identifier, None, 0, None))).2, [(i16::MIN, i16::MAX), (0, 1), (0, 0)]);
}

#[test]
fn a_part_of_the_peaks_is_the_same_as_in_the_whole() {
    let place = Place::new();
    let proxies = place.proxies();
    let path = place.take("part.wav");
    let identifier = record(&path, STEREO, &noise(STEREO, 100_000, 7));
    made(&proxies, &path);
    let ask = |from, count| read_peaks(&content(&proxies, || proxies.peaks(identifier, Some(256), from, count))).2;
    let whole = ask(0, None);
    assert_eq!(ask(100, Some(20)), whole[200..240]);
    assert_eq!(ask(380, Some(1_000)), whole[760..], "past the end: what there is");
    assert!(ask(u64::MAX, None).is_empty());
    assert!(matches!(proxies.peaks(identifier, Some(300), 0, None), Answer::Wrong(_)));
}

/// Opens a picture and gives its rows of pixels, one byte for each pixel.
fn read_picture(file: &[u8]) -> Vec<Vec<bool>> {
    assert_eq!(&file[..8], b"\x89PNG\r\n\x1a\n");
    let (mut at, mut packed, mut size) = (8, Vec::new(), (0, 0));
    while at < file.len() {
        let number = |at: usize| u32::from_be_bytes(file[at..at + 4].try_into().unwrap()) as usize;
        let content = &file[at + 8..at + 8 + number(at)];
        match &file[at + 4..at + 8] {
            b"IHDR" => size = (number(at + 8), number(at + 12)),
            b"IDAT" => packed.extend(content),
            _ => {}
        }
        at += 12 + number(at);
    }
    let mut bytes = Vec::new();
    flate2::read::ZlibDecoder::new(&packed[..]).read_to_end(&mut bytes).unwrap();
    let rows: Vec<Vec<bool>> = bytes.chunks(size.0 / 8 + 1).map(|row| (0..size.0).map(|across| row[1 + across / 8] & (0x80 >> (across % 8)) != 0).collect()).collect();
    assert_eq!(rows.len(), size.1);
    rows
}

#[test]
fn the_picture_has_a_lane_for_each_channel() {
    let place = Place::new();
    let proxies = place.proxies();
    // The first channel is silent, and the second is loud in its second half.
    let frames = 480_000;
    let mut audio = vec![0u8; frames * 6];
    for frame in frames / 2..frames {
        audio[frame * 6 + 5] = if frame % 2 == 0 { 0x7F } else { 0x81 };
    }
    let path = place.take("picture.wav");
    let identifier = record(&path, STEREO, &audio);
    made(&proxies, &path);
    let rows = read_picture(&content(&proxies, || proxies.picture(identifier)));
    assert_eq!((rows.len(), rows[0].len()), (240, 1_200));
    let height = |lane: usize, across: usize| rows[lane * 120..][..120].iter().filter(|row| row[across]).count();
    assert!((0..1_200).all(|across| height(0, across) == 1), "silence is a line");
    assert!((0..590).all(|across| height(1, across) == 1));
    assert!((610..1_200).all(|across| height(1, across) >= 118));
    // Fewer points than columns, and many channels.
    let format = Format { channels: 32, ..STEREO };
    let path = place.take("short.wav");
    let identifier = record(&path, format, &noise(format, 600, 3));
    made(&proxies, &path);
    let rows = read_picture(&content(&proxies, || proxies.picture(identifier)));
    assert_eq!(rows.len(), 32 * 16);
    assert!((0..1_200).all(|across| rows.iter().any(|row| row[across])), "no empty column");
}

/// Decodes a listening proxy as a player does: the header, then every packet, without the delay and what is after the end.
fn hear(file: &[u8]) -> (usize, Vec<f32>) {
    let (mut packets, mut at, mut end, mut sequence) = (Vec::new(), 0, 0, 0);
    while at < file.len() {
        let count = usize::from(file[at + 26]);
        assert_eq!(&file[at..at + 4], b"OggS");
        assert_eq!(u32::from_le_bytes(file[at + 18..at + 22].try_into().unwrap()), sequence);
        sequence += 1;
        end = u64::from_le_bytes(file[at + 6..at + 14].try_into().unwrap());
        let mut start = at + 27 + count;
        let mut packet = Vec::new();
        for part in &file[at + 27..at + 27 + count] {
            packet.extend(&file[start..start + usize::from(*part)]);
            start += usize::from(*part);
            if *part < 255 {
                packets.push(std::mem::take(&mut packet));
            }
        }
        at = start;
    }
    assert!(packets[0].starts_with(b"OpusHead\x01") && packets[1].starts_with(b"OpusTags"));
    let channels = usize::from(packets[0][9]);
    let delay = usize::from(u16::from_le_bytes([packets[0][10], packets[0][11]]));
    let mut decoder = Decoder::new(SampleRate::Hz48000, if channels == 2 { Channels::Stereo } else { Channels::Mono }).unwrap();
    let mut heard = Vec::new();
    for packet in &packets[2..] {
        let mut samples = vec![0f32; 960 * channels];
        assert_eq!(decoder.decode_float(packet, &mut samples, false).unwrap(), 960);
        heard.extend(samples);
    }
    heard.truncate(end as usize * channels);
    (channels, heard.split_off(delay * channels))
}

/// Gives how much of one channel is the tone of `frequency`: 0.5 for a tone at half of full scale.
fn level_of(frequency: f64, samples: impl Iterator<Item = f32>) -> f64 {
    let (mut sine, mut cosine, mut count) = (0.0, 0.0, 0.0);
    for (number, sample) in samples.enumerate() {
        let turn = number as f64 * frequency * std::f64::consts::TAU / 48_000.0;
        sine += f64::from(sample) * turn.sin();
        cosine += f64::from(sample) * turn.cos();
        count += 1.0;
    }
    2.0 * f64::hypot(sine, cosine) / count
}

#[test]
fn the_listening_proxy_has_the_sound_and_the_length_of_the_recording() {
    let place = Place::new();
    let proxies = place.proxies();
    for (channels, heard_channels) in [(1, 1), (2, 2), (5, 1)] {
        let frames = 144_123;
        let path = place.take(&format!("{channels}.wav"));
        let identifier = record(&path, Format { channels, ..STEREO }, &tone(1_000.0, frames, channels));
        let state = made(&proxies, &path);
        assert_eq!(state["listening"]["mix"], listening::mix_name(channels));
        let file = content(&proxies, || proxies.listening(identifier, 0, None));
        let (count, heard) = hear(&file);
        assert_eq!((count, heard.len()), (heard_channels, frames * heard_channels));
        let level = level_of(1_000.0, heard.iter().copied().step_by(count));
        assert!((level - 0.5).abs() < 0.02, "{channels} channels: {level}");
        // From second 1 on, one second: its pages, that start and end at most a second away.
        let part = |most: usize| pages::part(&mut std::io::Cursor::new(&file), pages::TIME_RATE, u64::MAX, most).unwrap();
        assert!(part(file.len()).is_some() && part(500).is_none(), "a part is given up when it is too long, not when it is complete");
        let (_, heard) = hear(&content(&proxies, || proxies.listening(identifier, 1, Some(1))));
        assert!((48_000..=144_000).contains(&(heard.len() / count)), "{}", heard.len());
    }
}

#[test]
fn a_rate_that_opus_does_not_take_gets_peaks_and_the_reason() {
    let place = Place::new();
    let proxies = place.proxies();
    let format = Format { sample_rate: 44_100, ..STEREO };
    let path = place.take("rate.wav");
    let identifier = record(&path, format, &noise(format, 5_000, 1));
    let state = made(&proxies, &path);
    assert_eq!((&state["state"], &state["listening"]), (&json!("ready"), &Value::Null));
    assert!(state["no_listening"].as_str().unwrap().contains("44100"));
    assert!(matches!(proxies.listening(identifier, 0, None), Answer::Failed(_)));
    assert!(matches!(proxies.picture(identifier), Answer::Ready(_)));
}

#[test]
fn a_growing_recording_gets_nothing_until_it_is_closed() {
    let place = Place::new();
    let proxies = place.proxies();
    let (path, identifier) = (place.take("growing.wav"), Uuid::from_u128(77));
    let audio = noise(STEREO, 60_000, 5);
    for length in [120_000, 240_000] {
        std::fs::write(&path, wave_file(STEREO, identifier, None, &audio[..length])).unwrap();
        assert_eq!(made(&proxies, &path)["state"], "growing");
        assert!(matches!(proxies.peaks(identifier, None, 0, None), Answer::Failed(state) if state["reason"] == NOT_FINISHED));
        assert!(!place.settings().folder.exists(), "nothing is made");
    }
    write_take(&path, STEREO, identifier, &audio);
    let pairs = read_peaks(&content(&proxies, || proxies.peaks(identifier, Some(1_024), 0, None))).2;
    assert!(pairs == direct_peaks(STEREO, &audio, 1_024), "asked for by its UUID alone, after the close");
}

#[test]
fn a_changed_source_never_shows_its_old_proxies() {
    let place = Place::new();
    let proxies = place.proxies();
    let path = place.take("changed.wav");
    let old = noise(STEREO, 50_000, 1);
    let identifier = record(&path, STEREO, &old);
    made(&proxies, &path);
    // Other audio of the same length with a new checksum.
    let new = noise(STEREO, 50_000, 2);
    write_take(&path, STEREO, identifier, &new);
    assert!(matches!(proxies.peaks(identifier, Some(256), 0, None), Answer::Waiting(_)), "not the old ones");
    assert!(read_peaks(&content(&proxies, || proxies.peaks(identifier, Some(256), 0, None))).2 == direct_peaks(STEREO, &new, 256));
    // One sample changed, with the old checksum in the header.
    let mut bytes = std::fs::read(&path).unwrap();
    let last = bytes.len() - 100;
    bytes[last] ^= 1;
    std::fs::write(&path, &bytes).unwrap();
    assert!(!matches!(proxies.picture(identifier), Answer::Ready(_)));
    assert!(proxies.wait(LONGEST));
    let Answer::Failed(state) = proxies.picture(identifier) else { panic!("it must be refused") };
    assert!(state["reason"].as_str().unwrap().contains("checksum is different"), "{state}");
    assert!(proxies.wait(Duration::ZERO), "the same file is not read again and again");
    // The right audio again: the proxies come back.
    bytes[last] ^= 1;
    std::fs::write(&path, &bytes).unwrap();
    content(&proxies, || proxies.picture(identifier));
}

#[test]
fn a_moved_recording_keeps_its_proxies_and_a_lost_one_has_none() {
    let place = Place::new();
    let (path, moved) = (place.take("first.wav"), place.take("second.wav"));
    let identifier = record(&path, STEREO, &noise(STEREO, 3_000, 1));
    made(&place.proxies(), &path);
    let lookup = |path: PathBuf| Proxies::new(place.settings(), Box::new(move |_| vec![path.clone()]), all_free());
    // Another start of the Tap: the cache knows where the recording was.
    assert!(matches!(place.proxies().picture(identifier), Answer::Ready(_)));
    std::fs::rename(&path, &moved).unwrap();
    assert!(matches!(place.proxies().picture(identifier), Answer::NotFound));
    assert!(matches!(lookup(moved.clone()).picture(identifier), Answer::Ready(_)), "nothing is made again");
    // Another recording at the place that the lookup gives is not taken for this one.
    record(&moved, STEREO, &noise(STEREO, 3_000, 2));
    assert!(matches!(lookup(moved).picture(identifier), Answer::NotFound));
}

#[test]
fn the_source_is_only_read_and_the_cache_is_not_beside_it() {
    let place = Place::new();
    let path = place.take("kept.wav");
    let identifier = record(&path, STEREO, &noise(STEREO, 30_000, 1));
    let mut permissions = std::fs::metadata(&path).unwrap().permissions();
    permissions.set_readonly(true);
    std::fs::set_permissions(&path, permissions).unwrap();
    let seen = || (std::fs::read(&path).unwrap(), std::fs::metadata(&path).unwrap().modified().unwrap(), std::fs::read_dir(path.parent().unwrap()).unwrap().count());
    let before = seen();
    assert_eq!(made(&place.proxies(), &path)["state"], "ready");
    for folder in [place.0.join("recordings"), place.0.join("recordings/cache"), place.0.clone()] {
        std::fs::create_dir_all(&folder).unwrap();
        let proxies = Proxies::new(Settings { folder: folder.clone(), ..place.settings() }, Box::new(|_| Vec::new()), all_free());
        let state = made(&proxies, &path);
        assert!(state["reason"].as_str().unwrap().contains("choose another folder"), "{}: {state}", folder.display());
        let _ = std::fs::remove_dir(place.0.join("recordings/cache"));
        assert!(matches!(proxies.picture(identifier), Answer::Failed(_)));
    }
    assert!(seen() == before);
}

#[test]
fn a_damaged_cache_file_is_found_and_made_again() {
    let place = Place::new();
    let path = place.take("damaged.wav");
    let audio = noise(STEREO, 90_000, 9);
    let identifier = record(&path, STEREO, &audio);
    made(&place.proxies(), &path);
    let expected = direct_peaks(STEREO, &audio, 256);
    let peaks_file = place.cached(identifier).join(peaks_name(256));
    let whole = std::fs::read(&peaks_file).unwrap();
    let mut flipped = whole.clone();
    flipped[1_000] ^= 4;
    let record_file = peaks_file.with_file_name("record.json");
    let damages: [(&str, &dyn Fn()); 5] = [
        ("a changed bit", &|| std::fs::write(&peaks_file, &flipped).unwrap()),
        ("cut short", &|| std::fs::write(&peaks_file, &whole[..whole.len() / 2]).unwrap()),
        ("deleted", &|| std::fs::remove_file(&peaks_file).unwrap()),
        ("a record that is no record", &|| std::fs::write(&record_file, "{\"form\": 1, \"sour").unwrap()),
        ("the whole cache deleted", &|| std::fs::remove_dir_all(place.settings().folder).unwrap()),
    ];
    let same = place.proxies();
    for (name, damage) in damages {
        // The proxies that have read the good file, and a new start of the Tap.
        for proxies in [&same, &place.proxies()] {
            content(proxies, || proxies.peaks(identifier, Some(256), 0, None));
            assert!(proxies.wait(LONGEST));
            damage();
            assert!(matches!(proxies.peaks(identifier, Some(256), 0, None), Answer::Waiting(_)), "{name}");
            assert!(read_peaks(&content(proxies, || proxies.peaks(identifier, Some(256), 0, None))).2 == expected, "{name}");
            assert!(proxies.wait(LONGEST));
        }
    }
}

#[test]
fn the_size_limit_deletes_what_was_not_used_for_the_longest_time_and_nothing_else() {
    let place = Place::new();
    // Each takes about 100 kilobytes, and some 170 more must be free before the work.
    let settings = Settings { size_limit: 500_000, ..place.settings() };
    let proxies = Proxies::new(settings.clone(), Box::new(|_| Vec::new()), all_free());
    std::fs::create_dir_all(settings.folder.join("my own folder")).unwrap();
    std::fs::write(settings.folder.join("my own folder/song.wav"), "keep").unwrap();
    let mut identifiers = Vec::new();
    for number in 0..10u64 {
        let path = place.take(&format!("{number}.wav"));
        identifiers.push(record(&path, STEREO, &noise(STEREO, 480_000, number as u32)));
        assert_eq!(made(&proxies, &path)["state"], "ready");
        let used = std::time::SystemTime::now() - Duration::from_secs(1_000 - number);
        File::options().append(true).open(place.cached(identifiers[number as usize]).join("record.json")).unwrap().set_modified(used).unwrap();
        // The first one is used again and again.
        assert!(matches!(proxies.picture(identifiers[0]), Answer::Ready(_)), "after number {number}");
        assert!(proxies.status()["cache"]["bytes"].as_u64().unwrap() <= settings.size_limit);
    }
    let kept: Vec<Uuid> = proxies.0.cache.contents().into_iter().map(|(key, ..)| key.identifier).collect();
    assert!(kept.contains(&identifiers[0]) && kept.contains(&identifiers[9]) && !kept.contains(&identifiers[1]), "{kept:?}");
    // One that can never fit is refused, and what is there stays.
    let before = proxies.0.cache.contents().len();
    let small = Proxies::new(Settings { size_limit: 30_000, ..settings.clone() }, Box::new(|_| Vec::new()), all_free());
    let path = place.take("large.wav");
    record(&path, STEREO, &noise(STEREO, 1_000, 1));
    assert!(made(&small, &path)["reason"].as_str().unwrap().contains("size limit"));
    assert_eq!(proxies.0.cache.contents().len(), before);
    proxies.clear();
    assert_eq!(proxies.status()["cache"]["recordings"], 0);
    assert_eq!(std::fs::read_to_string(settings.folder.join("my own folder/song.wav")).unwrap(), "keep");
}

#[test]
fn a_disk_that_is_almost_full_is_left_alone() {
    let place = Place::new();
    let proxies = Proxies::new(Settings { free_space: u64::MAX / 2, ..place.settings() }, Box::new(|_| Vec::new()), all_free());
    let path = place.take("take.wav");
    record(&path, STEREO, &noise(STEREO, 1_000, 1));
    let state = made(&proxies, &path);
    assert_eq!((&state["state"], &state["reason"]), (&json!("failed"), &json!("the disk of the cache is almost full")));
    assert_eq!(std::fs::read_dir(place.settings().folder).unwrap().count(), 0, "no rest is left");
}

/// The Linux device `/dev/full` answers each write as a full disk does.
#[cfg(target_os = "linux")]
#[test]
fn a_disk_that_fills_up_while_the_proxy_is_written_leaves_the_peaks() {
    let place = Place::new();
    let path = place.take("take.wav");
    let identifier = record(&path, STEREO, &noise(STEREO, 480_000, 1));
    made(&place.proxies(), &path);
    let folder = place.cached(identifier);
    std::os::unix::fs::symlink("/dev/full", folder.join("listening.opus.unfinished")).unwrap();
    // Another bit rate, so that the listening proxy is made again.
    let proxies = Proxies::new(Settings { bit_rate: 96_000, ..place.settings() }, Box::new(|_| Vec::new()), all_free());
    let state = made(&proxies, &path);
    assert!(state["reason"].as_str().unwrap().contains("No space left"), "{state}");
    assert!(!folder.join("listening.opus.unfinished").exists());
    assert!(matches!(proxies.peaks(identifier, None, 0, None), Answer::Ready(_)));
    // Asked for again, with space.
    assert_eq!(made(&proxies, &path)["listening"]["bit_rate"], 96_000);
}

/// A real disk of 256 kilobytes. It needs a mount, so it runs only when it is asked for:
/// `docker run --rm --network none --user 1000 --tmpfs /small:size=256k,mode=1777 -v <test program>:/test:ro -e SMALL_DISK=/small ubuntu:24.04 /test a_real_full_disk --ignored`
#[test]
#[ignore = "needs a small disk in SMALL_DISK"]
fn a_real_full_disk_stops_one_job_and_no_other() {
    let place = Place::new();
    let disk = PathBuf::from(std::env::var("SMALL_DISK").expect("SMALL_DISK is a folder on a small disk"));
    let proxies = Proxies::new(Settings { folder: disk.join("proxies"), ..place.settings() }, Box::new(|_| Vec::new()), all_free());
    let (large, small) = (place.take("large.wav"), place.take("small.wav"));
    record(&large, STEREO, &noise(STEREO, 48_000 * 60 * 5, 1));
    record(&small, STEREO, &noise(STEREO, 4_800, 1));
    println!("free: {:?}", cache::free_space(&disk));
    let state = made(&proxies, &large);
    println!("{state}");
    assert_eq!(state["state"], "failed");
    // The check before the work stopped that one. A write that finds the disk full in the middle:
    let source = Source::open(&large).unwrap();
    let key = Key { identifier: source.identifier, checksum: source.stored_checksum.clone().unwrap() };
    proxies.0.cache.make_folder(&key).unwrap();
    let mut file = proxies.0.cache.create(&key, "picture.png").unwrap();
    let written = std::iter::repeat_n([1u8; 4_096], 100).try_for_each(|block| file.write_all(&block)).and_then(|()| proxies.0.cache.keep(&key, "picture.png", file).map(|_| ()));
    assert_eq!(written.unwrap_err().raw_os_error(), Some(libc::ENOSPC));
    proxies.0.cache.delete_unfinished(&key);
    assert_eq!(std::fs::read_dir(disk.join("proxies")).unwrap().count(), 0);
    assert_eq!(made(&proxies, &small)["state"], "ready", "the next one fits");
}

#[test]
fn a_cancelled_job_leaves_nothing_and_is_not_started_by_a_question() {
    let place = Place::new();
    let proxies = place.proxies();
    let path = place.take("cancelled.wav");
    let identifier = record(&path, STEREO, &noise(STEREO, 300_000, 1));
    // Between two blocks: the job sees it at its first block.
    let progress = Progress::default();
    progress.cancelled.store(true, Ordering::Relaxed);
    let job = work::Job { cache: &proxies.0.cache, settings: &proxies.0.settings, progress: &progress, guard: &proxies.0.guard, is_read: &|_| false };
    assert_eq!(job.run(&path).unwrap_err(), Trouble::Cancelled);
    assert_eq!(std::fs::read_dir(place.settings().folder).unwrap().count(), 0);
    // While it waits for its turn: a job that never ends stands before it.
    proxies.state().working = true;
    assert!(matches!(proxies.make(None, Some(&path)), Answer::Ready(state) if state["state"] == "queued"));
    assert!(proxies.cancel(identifier));
    assert!(!proxies.cancel(identifier));
    let state = proxies.state_of(identifier).unwrap();
    assert_eq!((&state["state"], &state["reason"]), (&json!("failed"), &json!("cancelled")));
    proxies.state().working = false;
    assert_eq!(made(&proxies, &path)["state"], "ready", "asked for again");
}

#[test]
fn what_is_not_a_recording_is_refused() {
    let place = Place::new();
    let proxies = place.proxies();
    let path = place.take("text.wav");
    let refused = |bytes: &[u8]| {
        std::fs::write(&path, bytes).unwrap();
        matches!(proxies.make(None, Some(&path)), Answer::Wrong(_))
    };
    assert!(refused(b"this is not a wave file"));
    assert!(refused(b"RIFF\0\0\0\0WAVE"));
    let good = wave_file(STEREO, Uuid::from_u128(5), None, &[0; 60]);
    let text = String::from_utf8_lossy(&good).replace("FILE_UID", "OTHER_ID");
    assert!(refused(text.as_bytes()), "no UUID");
    assert!((13..good.len() - 60).all(|length| refused(&good[..length])), "cut short anywhere in its header");
    let with_chunks = |count: usize| [good.clone(), b"JUNK\0\0\0\0".repeat(count)].concat();
    assert!(!refused(&with_chunks(1000)) && refused(&with_chunks(1024)), "nothing but chunks");
    assert!(matches!(proxies.make(None, Some(&place.0)), Answer::Wrong(_)), "a folder");
    assert!(matches!(proxies.make(None, None), Answer::Wrong(_)));
    assert!(matches!(proxies.make(Some(Uuid::from_u128(9)), None), Answer::NotFound));
}

/// Gives the same file with sizes of 64 bits, as SPROCKETS writes them above 4 gigabytes. `audio` is what the chunk `ds64` says
/// of the audio. None: there is no such chunk.
fn long_file(short: &[u8], form: &[u8; 4], audio: Option<u64>) -> Vec<u8> {
    let size_at = short.windows(4).position(|window| window == b"data").unwrap() + 4;
    let sizes = audio.map(|audio| [&b"ds64\x1C\0\0\0"[..], &(short.len() as u64 + 28).to_le_bytes(), &audio.to_le_bytes(), &[0; 12]].concat()).unwrap_or_default();
    [&form[..], &[0xFF; 4], b"WAVE", &sizes, &short[12..size_at], &[0xFF; 4], &short[size_at + 4..]].concat()
}

#[test]
fn a_file_with_sizes_of_64_bits_gives_the_same_proxies() {
    let place = Place::new();
    let proxies = place.proxies();
    let mono = Format { channels: 1, ..STEREO };
    // An odd number of bytes, and a chunk after the audio: only the right size gives the right audio.
    let audio = noise(mono, 48_001, 3);
    let file = |number: u128| [wave_file(mono, Uuid::from_u128(number), Some(&checksum_text(Sha256::new_with_prefix(&audio))), &audio), b"LIST\x04\0\0\0INFO".to_vec()].concat();
    let length = audio.len() as u64;
    let short = place.take("short.wav");
    std::fs::write(&short, file(1)).unwrap();
    assert_eq!(made(&proxies, &short)["state"], "ready");
    let of = |number: u128| {
        let identifier = Uuid::from_u128(number);
        (content(&proxies, || proxies.peaks(identifier, Some(256), 0, None)), content(&proxies, || proxies.picture(identifier)))
    };
    for (number, form) in [(2, b"RF64"), (3, b"BW64")] {
        let path = place.take(&format!("long {number}.wav"));
        std::fs::write(&path, long_file(&file(number), form, Some(length))).unwrap();
        let state = made(&proxies, &path);
        assert_eq!((&state["state"], &state["frames"]), (&json!("ready"), &json!(48_001)), "{state}");
        assert!(of(number) == of(1));
    }
    // A wrong size is never believed: the checksum is of other audio then.
    for (number, said) in [(4, Some(length - 3)), (5, Some(length + 1_000)), (6, Some(u64::MAX)), (7, Some(0)), (8, None)] {
        let path = place.take(&format!("wrong {number}.wav"));
        std::fs::write(&path, long_file(&file(number), b"RF64", said)).unwrap();
        let state = made(&proxies, &path);
        assert!(state["state"] == "failed" && state["reason"].as_str().unwrap().contains("checksum"), "{said:?}: {state}");
    }
}

/// Writes the start of a take of 64 tracks, and leaves its audio of `length` bytes as a hole, which takes no room on the disk.
fn mostly_a_hole(path: &Path, identifier: Uuid, checksum: Option<&str>, length: u64) {
    let short = wave_file(TRACKS, identifier, checksum, &[]);
    let start = if short.len() as u64 + length - 8 < u64::from(u32::MAX) {
        [&short[..short.len() - 4], &(length as u32).to_le_bytes()].concat()
    } else {
        long_file(&short, b"RF64", Some(length))
    };
    std::fs::write(path, &start).unwrap();
    File::options().write(true).open(path).unwrap().set_len(start.len() as u64 + length).unwrap();
}

const TRACKS: Format = Format { sample: SampleFormat::Integer24, channels: 64, sample_rate: 48_000 };

/// The last whole frame that fits in 32 bits, the first one that does not, and the longest take of SPROCKETS.
#[test]
fn the_length_of_the_audio_is_right_on_both_sides_of_4_gigabytes() {
    let place = Place::new();
    let path = place.take("take.wav");
    for frames in [22_369_617, 22_369_621, 22_369_622, 601 * 48_000] {
        mostly_a_hole(&path, Uuid::from_u128(1), None, frames * 192);
        let source = crate::wave::Source::open(&path).unwrap();
        assert_eq!((source.frames(), source.stored_checksum.is_none()), (frames, true));
    }
}

/// Reads a take above 4 gigabytes to its end. Run it with --release --ignored --nocapture.
#[test]
#[ignore = "reads 4 gigabytes some times"]
fn a_take_above_4_gigabytes_gives_proxies_and_does_not_fill_the_memory() {
    let place = Place::new();
    let (path, identifier, frames) = (place.take("take.wav"), Uuid::from_u128(1), 22_400_000u64);
    let (mut checksum, second) = (Sha256::new(), vec![0; TRACKS.frame_size() * 100_000]);
    (0..frames / 100_000).for_each(|_| checksum.update(&second));
    mostly_a_hole(&path, identifier, Some(&checksum_text(checksum)), frames * 192);
    let proxies = place.proxies();
    assert!(matches!(proxies.make(None, Some(&path)), Answer::Ready(_)));
    assert!(proxies.wait(LONGEST * 10));
    let state = proxies.state_of(identifier).unwrap();
    assert_eq!((&state["state"], &state["frames"]), (&json!("ready"), &json!(frames)), "{state}");
    // On Linux only: the most memory that the program ever had.
    if let Ok(status) = std::fs::read_to_string("/proc/self/status") {
        let most = status.lines().find_map(|line| line.strip_prefix("VmHWM:")).and_then(|line| line.trim().split(' ').next()?.parse::<u64>().ok()).unwrap();
        println!("{state}\nthe most memory: {most} kilobytes");
        assert!(most < 200_000, "{most} kilobytes");
    }
}

/// The time for an hour of stereo, 1 gigabyte. Run it with --release --ignored --nocapture.
#[test]
#[ignore = "writes 1 gigabyte and takes some time"]
fn an_hour_of_stereo() {
    let place = Place::new();
    let path = place.take("hour.wav");
    let minute = noise(STEREO, 48_000 * 60, 1);
    let mut checksum = Sha256::new();
    (0..60).for_each(|_| checksum.update(&minute));
    let (identifier, length) = (Uuid::from_u128(60), minute.len() as u32 * 60);
    let mut file = File::create(&path).unwrap();
    let mut header = wave_file(STEREO, identifier, Some(&checksum_text(checksum)), &[]);
    let size_at = header.len() - 4;
    header[size_at..].copy_from_slice(&length.to_le_bytes());
    file.write_all(&header).unwrap();
    (0..60).for_each(|_| file.write_all(&minute).unwrap());
    drop(file);
    let proxies = place.proxies();
    let start = Instant::now();
    assert!(matches!(proxies.make(None, Some(&path)), Answer::Ready(_)));
    while !matches!(proxies.picture(identifier), Answer::Ready(_)) {
        assert!(start.elapsed() < LONGEST * 5);
        std::thread::sleep(Duration::from_millis(10));
    }
    println!("peaks and picture: {:.2} s", start.elapsed().as_secs_f64());
    assert!(proxies.wait(LONGEST * 5));
    println!("listening proxy too: {:.2} s", start.elapsed().as_secs_f64());
    println!("{}", proxies.state_of(identifier).unwrap());
    // A new start of the Tap: the files are checked again when they are opened.
    let proxies = place.proxies();
    for (name, level) in [("a page of peaks", None), ("the finest peaks", Some(256)), ("the finest peaks again", Some(256))] {
        let start = Instant::now();
        let Answer::Ready(bytes) = proxies.peaks(identifier, level, 0, None) else { panic!("not there") };
        println!("{name}: {:.1} ms, {} bytes", start.elapsed().as_secs_f64() * 1_000.0, bytes.len());
        assert!(start.elapsed() < Duration::from_secs(1));
    }
}
