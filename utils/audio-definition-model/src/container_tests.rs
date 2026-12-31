// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of container.rs: damaged files at every length, and files above 4 gigabytes by arithmetic and as sparse files.

use super::*;
use crate::declaration::{AudioFacts, Declaration};
use std::io::Write;

/// A folder that goes away with the test.
pub(crate) struct Folder(pub PathBuf);

impl Folder {
    pub fn new(name: &str) -> Folder {
        let path = std::env::temp_dir().join(format!("wbs-audio-definition-model-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Folder(path)
    }

    pub fn file(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.0.join(name);
        // Removed first: ext4 sends a file to the disk at once when it is written over, and some tests do that 6000 times.
        let _ = std::fs::remove_file(&path);
        std::fs::write(&path, bytes).unwrap();
        path
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Gives a plain format chunk: 24-bit PCM (Pulse-Code Modulation) at 48 kHz.
pub(crate) fn format_chunk(channel_count: u16) -> Vec<u8> {
    let frame_size = channel_count * 3;
    [&1u16.to_le_bytes()[..], &channel_count.to_le_bytes(), &48_000u32.to_le_bytes(), &(48_000 * u32::from(frame_size)).to_le_bytes(), &frame_size.to_le_bytes(), &24u16.to_le_bytes()].concat()
}

/// Gives a whole file of `chunks`.
pub(crate) fn wave_bytes(chunks: &[(&ChunkName, &[u8])]) -> Vec<u8> {
    let layout = lay_out(&chunks.iter().map(|(name, content)| (**name, content.len() as u64)).collect::<Vec<_>>());
    let mut bytes = layout.start;
    for (header, (_, content)) in layout.headers.iter().zip(chunks) {
        bytes.extend(header);
        bytes.extend(*content);
        bytes.resize(bytes.len() + content.len() % 2, 0);
    }
    assert_eq!(bytes.len() as u64, layout.file_length);
    bytes
}

/// Gives a stereo file with a model.
fn model_file() -> Vec<u8> {
    let declaration: Declaration = serde_json::from_str(r#"{"programme": {"name": "News"}, "sources": [{"name": "Mix", "audio": {"bed": {"pack": "AP_00010002", "tracks": [1, 2]}}}]}"#).unwrap();
    let (model, allocation) = declaration.build(AudioFacts { channel_count: 2, sample_rate: 48_000, bit_depth: 24 }).unwrap();
    wave_bytes(&[(b"fmt ", &format_chunk(2)), (b"chna", &allocation.write().unwrap()), (b"data", &[7; 12]), (b"axml", &Document::new(model).write()), (b"LIST", b"odd")])
}

/// Reads all that can be read of the file. Why: nothing in it may stop the program.
fn read_all(path: &Path) -> Result<(Document, ChannelAllocation), String> {
    let wave = WaveFile::open(path)?;
    let document = wave.document()?.ok_or("no axml")?;
    let allocation = wave.channel_allocation()?.ok_or("no chna")?;
    if let Some(model) = document.model() {
        crate::check(model, Some((&allocation, wave.format.channel_count)));
    }
    Ok((document, allocation))
}

#[test]
fn a_file_that_is_cut_short_anywhere_is_told() {
    let folder = Folder::new("cut");
    let bytes = model_file();
    let whole = read_all(&folder.file("whole.wav", &bytes)).unwrap();
    let axml_end = bytes.windows(4).position(|window| window == b"LIST").unwrap();
    for length in 0..bytes.len() {
        let path = folder.file("cut.wav", &bytes[..length]);
        match read_all(&path) {
            // The padding byte in front of LIST may be cut too.
            Ok(read) => assert!(length + 1 >= axml_end && read == whole, "{length}"),
            Err(error) => assert!(length < axml_end && (error.contains("cut.wav") || error.starts_with("no ")), "{length}: {error}"),
        }
        if let Ok(wave) = WaveFile::open(&path) {
            let is_told = wave.damaged_at.is_some() || wave.chunks.iter().any(|chunk| chunk.is_cut_short) || !wave.has_chunk(b"LIST");
            assert!(is_told || length + 1 == bytes.len(), "{length}");
        }
    }
}

/// Changes bytes of the file by a fixed series of numbers.
#[test]
fn damaged_bytes_never_stop_the_program() {
    let folder = Folder::new("damaged");
    for bytes in [model_file(), long_form(&model_file())] {
        read_all(&folder.file("whole.wav", &bytes)).unwrap();
        let mut number = 1u64;
        let mut next = |limit: usize| {
            number = number.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (number >> 33) as usize % limit
        };
        for _ in 0..3000 {
            let mut damaged = bytes.clone();
            for _ in 0..=next(4) {
                let at = next(bytes.len());
                damaged[at] = [0, 0xFF, next(256) as u8][next(3)];
            }
            let _ = read_all(&folder.file("damaged.wav", &damaged));
        }
    }
}

/// Gives the same file with 64-bit sizes, as RF64.
fn long_form(bytes: &[u8]) -> Vec<u8> {
    let data = bytes.windows(4).position(|window| window == b"data").unwrap();
    let mut sizes = Vec::new();
    sizes.extend((bytes.len() as u64 - 8 + 36).to_le_bytes());
    sizes.extend(u64::from(bytes[data + 4]).to_le_bytes());
    sizes.extend([0; 12]);
    let mut long = [b"RF64\xFF\xFF\xFF\xFFWAVE", &header(b"ds64", 28)[..], &sizes, &bytes[12..]].concat();
    long[data + 36 + 4..data + 36 + 8].fill(0xFF);
    long
}

#[test]
fn wrong_forms_are_refused() {
    let folder = Folder::new("forms");
    let format = format_chunk(2);
    let good = wave_bytes(&[(b"fmt ", &format), (b"data", &[0; 6])]);
    let long = long_form(&good);
    let mut no_sizes = long.clone();
    no_sizes[12..16].copy_from_slice(b"JUNK");
    let mut many_rows = long.clone();
    many_rows[44..48].fill(0xFF);
    let mut missing_row = long.clone();
    missing_row[52..56].fill(0xFF);
    let twice = wave_bytes(&[(b"fmt ", &format), (b"axml", b"<a/>"), (b"axml", b"<a/>"), (b"data", &[0; 6])]);
    let no_channels = wave_bytes(&[(b"fmt ", &format_chunk(0)), (b"data", &[0; 6])]);
    for (bytes, reason) in [
        (b"RIFF".to_vec(), "not a WAVE"),
        (good.iter().map(|byte| byte.to_ascii_lowercase()).collect(), "not a WAVE"),
        (wave_bytes(&[(b"data", &[0; 6])]), "no format"),
        (wave_bytes(&[(b"fmt ", &format)]), "no audio"),
        (wave_bytes(&[(b"fmt ", &format[..14]), (b"data", &[0; 6])]), "shorter than 16"),
        (no_channels, "no channels"),
        (no_sizes, "not ds64"),
        (many_rows, "ds64 chunk says"),
        (missing_row, "missing in ds64"),
    ] {
        let error = WaveFile::open(&folder.file("form.wav", &bytes)).unwrap_err();
        assert!(error.contains(reason), "{reason}: {error}");
    }
    assert!(WaveFile::open(&folder.file("twice.wav", &twice)).unwrap().document().unwrap_err().contains("more than one chunk axml"));
    assert_eq!(WaveFile::open(&folder.file("long.wav", &long)).unwrap().audio.length, 6);
}

const FOUR_GIGABYTES: u64 = 1 << 32;

/// Section 2.4: a size field that is not full is used, and a full one says that the size is in `ds64`.
#[test]
fn the_form_changes_at_4_gigabytes() {
    // The form type, the headers of two chunks and the format chunk.
    let others = 4 + 8 + 16 + 8;
    let sizes = |audio: u64| lay_out(&[(*b"fmt ", 16), (*b"data", audio)]);
    let largest = sizes(FOUR_GIGABYTES - 2 - others);
    assert_eq!((&largest.start[..], largest.file_length), (&b"RIFF\xFE\xFF\xFF\xFFWAVE"[..], FOUR_GIGABYTES + 6));
    let audio = FOUR_GIGABYTES - others;
    let long = sizes(audio);
    assert_eq!(&long.start[..20], b"BW64\xFF\xFF\xFF\xFFWAVEds64\x1C\0\0\0");
    assert_eq!(long.start[20..28], (long.file_length - 8).to_le_bytes());
    assert_eq!(long.start[28..36], audio.to_le_bytes());
    assert_eq!(long.start[36..], [0; 12], "the dummy number, and no table");
    assert_eq!(long.headers[1], *b"data\xFF\xFF\xFF\xFF");
    assert_eq!(long.file_length, 48 + 8 + 16 + 8 + audio);
    // An odd length has its padding byte.
    assert_eq!(sizes(audio + 1).file_length, long.file_length + 2);
}

/// Makes a sparse file of `chunks`, whose contents are zero bytes.
fn sparse_file(path: &Path, chunks: &[(ChunkName, u64)], contents: &[(usize, &[u8])]) -> FileLayout {
    let layout = lay_out(chunks);
    let mut file = File::create(path).unwrap();
    file.write_all(&layout.start).unwrap();
    for (number, (header, (_, length))) in layout.headers.iter().zip(chunks).enumerate() {
        file.write_all(header).unwrap();
        let start = file.stream_position().unwrap();
        for (_, content) in contents.iter().filter(|(chunk, _)| *chunk == number) {
            file.write_all(content).unwrap();
        }
        file.seek(SeekFrom::Start(start + length + length % 2)).unwrap();
    }
    file.set_len(layout.file_length).unwrap();
    layout
}

/// Two chunks above 4 gigabytes: the audio, and one that needs the table of `ds64`. The model is behind both.
#[test]
fn a_sparse_file_above_4_gigabytes_is_read() {
    let folder = Folder::new("sparse");
    let path = folder.0.join("long.wav");
    let (format, model) = (format_chunk(2), b"<audioFormatExtended/>");
    let audio = 6 * FOUR_GIGABYTES / 4;
    let chunks = [(*b"fmt ", 16), (*b"data", audio), (*b"save", FOUR_GIGABYTES + 1), (*b"axml", model.len() as u64)];
    let layout = sparse_file(&path, &chunks, &[(0, &format), (3, model)]);
    assert_eq!(layout.start.len(), 48 + 12);
    let wave = WaveFile::open(&path).unwrap();
    assert_eq!((wave.form, wave.audio.length, wave.audio_size_is_known, wave.damaged_at), (*b"BW64", audio, true, None));
    assert_eq!(wave.chunks.iter().map(|chunk| (chunk.name, chunk.length)).skip(1).collect::<Vec<_>>(), chunks);
    assert!(wave.document().unwrap().unwrap().model().is_some());
    // Cut in the audio: the length in ds64 is not believed.
    File::options().write(true).open(&path).unwrap().set_len(FOUR_GIGABYTES).unwrap();
    assert!(WaveFile::open(&path).unwrap().audio.is_cut_short);
}

/// The way that SPROCKETS writes above 4 gigabytes today: a RIFF file whose size fields are full.
#[test]
fn a_riff_file_with_a_full_size_field_goes_to_its_end() {
    let folder = Folder::new("full");
    let mut bytes = wave_bytes(&[(b"fmt ", &format_chunk(1)), (b"data", &[1; 9])]);
    let at = bytes.len() - 14;
    bytes[at..at + 4].fill(0xFF);
    let wave = WaveFile::open(&folder.file("full.wav", &bytes)).unwrap();
    assert_eq!((wave.audio.length, wave.audio_size_is_known), (9, false), "whole frames, without the padding byte");
    // The same, above 4 gigabytes: the bytes behind the largest number are audio, and not a damaged chunk.
    let path = folder.file("long.wav", &bytes[..at + 4]);
    let audio = 6 * (FOUR_GIGABYTES / 4);
    File::options().write(true).open(&path).unwrap().set_len(at as u64 + 4 + audio).unwrap();
    let wave = WaveFile::open(&path).unwrap();
    assert_eq!((wave.audio.length, wave.audio_size_is_known, wave.damaged_at), (audio - audio % 3, false, None));
}

/// A chunk that says it is longer than what is read, in a sparse file: no memory is taken for it.
#[test]
fn metadata_that_is_too_long_is_refused() {
    let folder = Folder::new("too-long");
    let path = folder.0.join("long.wav");
    sparse_file(&path, &[(*b"fmt ", 16), (*b"data", 6), (*b"axml", MOST_METADATA + 1)], &[(0, &format_chunk(2))]);
    assert!(WaveFile::open(&path).unwrap().document().unwrap_err().contains("more than"));
}
