// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Files that others made are read, checked, and written again without a change.
//!
//! No such file is in this repository. The EBU (European Broadcasting Union) publishes some under the Apache License 2.0, in the
//! repositories libadm, libbw64 and ebu-adm-toolbox at github.com/ebu. To run this, clone them into one folder:
//! `WBS_ADM_SAMPLES=<folder> cargo test -p wbs-audio-definition-model --test public_samples -- --ignored --nocapture`.

use std::path::{Path, PathBuf};
use wbs_audio_definition_model::{check, ChannelAllocation, Document, WaveFile};

fn files_under(folder: &Path, files: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(folder).unwrap().flatten() {
        let path = entry.path();
        if entry.file_type().unwrap().is_dir() {
            files_under(&path, files);
        } else if path.extension().is_some_and(|extension| extension == "wav" || extension == "xml") {
            files.push(path);
        }
    }
}

/// Reads what the document says after it was written, and compares it.
fn same_again(document: &Document) {
    assert_eq!(&Document::read(&document.write()).unwrap(), document);
}

/// Reads one WAVE file. Gives what was found in it.
fn wave(path: &Path) -> Result<String, String> {
    let wave = WaveFile::open(path)?;
    let (document, allocation) = (wave.document()?, wave.channel_allocation()?);
    if let Some(allocation) = &allocation {
        // Not the same bytes: REAPER writes a space in the padding byte, where the recommendation asks for a zero.
        assert_eq!(ChannelAllocation::read(&allocation.write()?).as_ref(), Ok(allocation));
        assert_eq!(wave.content(b"chna")?.unwrap().len(), allocation.write()?.len());
    }
    let Some(document) = document else { return Ok("no axml".into()) };
    same_again(&document);
    let findings = document.model().map(|model| check(model, allocation.as_ref().map(|allocation| (allocation, wave.format.channel_count)))).unwrap_or_default();
    Ok(format!("{} objects, damaged at {:?}, findings: {}", document.model().map_or(0, |model| model.objects().count()), wave.damaged_at, findings.iter().map(ToString::to_string).collect::<Vec<_>>().join("; ")))
}

#[test]
#[ignore = "needs the public files, see the top of this file"]
fn public_files_are_read_and_written_again() {
    let folder = std::env::var_os("WBS_ADM_SAMPLES").expect("WBS_ADM_SAMPLES names the folder of the files");
    let mut files = Vec::new();
    files_under(Path::new(&folder), &mut files);
    files.sort();
    let mut refused = Vec::new();
    for path in &files {
        let result = if path.extension().is_some_and(|extension| extension == "xml") {
            Document::read(&std::fs::read(path).unwrap()).map(|document| {
                same_again(&document);
                "document".to_string()
            })
        } else {
            wave(path)
        };
        println!("{}: {result:?}", path.file_name().unwrap().to_string_lossy());
        if result.is_err() {
            refused.push(path.file_name().unwrap().to_string_lossy().into_owned());
        }
    }
    println!("{} files, refused: {refused:?}", files.len());
    // libbw64 has the first four to be refused: no ds64 chunk, no RIFF, no WAVE, a wrong size in the format chunk. The last one
    // is of libadm, and is not XML (Extensible Markup Language): it closes maxShortTerm as integratedLoudness.
    let meant_to_fail = |name: &String| ["nods64", "noriff", "nowave", "wrong_fmt", "loudness_metadata.xml"].iter().any(|part| name.contains(part));
    assert!(!files.is_empty() && refused.iter().all(meant_to_fail), "{refused:?}");
}
