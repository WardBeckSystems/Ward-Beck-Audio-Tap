// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The checks of a rendered file: the loudness (wbs-audio-profile), the layout and the headers (wbs-asset-checks), and that the
//! file says what was asked for. Each fault is told in words. Nothing is corrected.

use crate::header::loudness_fields;
use crate::manifest::DeliveredFile;
use crate::render::{finished_headers, Order, PlannedFile};
use crate::request::FileKind;
use serde::Serialize;
use std::path::Path;
use uuid::Uuid;
use wbs_asset_checks::{Checks, Limits};
use wbs_audio_definition_model::WaveFile;
use wbs_audio_profile::{Judgement, LimitResult, Outcome, Profile, Reading};
use wbs_ingest::Headers;

/// Why a file did not pass.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Fault {
    pub file: String,
    pub reason: String,
}

/// What came of the checks of a delivery that did not pass.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CheckReport {
    pub faults: Vec<Fault>,
    /// Every file with its measurements. The files themselves are gone.
    pub files: Vec<DeliveredFile>,
}

/// What the file has to be.
pub(crate) struct Expected<'file> {
    pub file: &'file PlannedFile<'file>,
    pub audio_sha256: &'file str,
    pub too_loud: u64,
    pub identifier: Uuid,
    pub timecode: Option<u64>,
    pub sample_count: u64,
}

/// What the checks found.
pub(crate) struct Findings {
    pub faults: Vec<String>,
    /// None: the file is a stem, which is not judged.
    pub judgement: Option<Judgement>,
}

/// Checks the finished file at `path`. An error: it could not be read.
pub(crate) fn check_file(path: &Path, expected: &Expected, order: &Order, measured: &Profile) -> Result<Findings, String> {
    let headers = finished_headers(path)?;
    let mut faults = measured.damage.clone();
    faults.extend(headers.severe());
    let limits = Limits { sample_rates: order.profile.sample_rate.iter().map(|rate| rate.value).collect(), ..Limits::default() };
    faults.extend(Checks(limits).faults(&headers));
    if expected.too_loud > 0 {
        faults.push(format!("{} samples are over full scale: the gain of the clip is too high", expected.too_loud));
    }
    check_audio(expected, measured, &mut faults);
    check_headers(expected, order, measured, &headers, &mut faults);
    check_model(path, expected, &mut faults)?;
    let judgement = measured.judgement.clone().filter(|_| expected.file.request.kind == FileKind::Programme);
    faults.extend(judgement.iter().flat_map(|judgement| judgement.limits.iter().filter_map(|limit| loudness_fault(limit, &judgement.target, order.request.accept_warnings))));
    Ok(Findings { faults, judgement })
}

/// Compares the audio that was read from the disk with the audio that was rendered.
fn check_audio(expected: &Expected, measured: &Profile, faults: &mut Vec<String>) {
    if measured.audio_sha256 != expected.audio_sha256 {
        faults.push("the audio on the disk is not the audio that was rendered".into());
    }
    if measured.file.frame_count != expected.sample_count {
        faults.push(format!("the file has {} samples and {} were rendered", measured.file.frame_count, expected.sample_count));
    }
}

/// Checks that each header that was written reads as it was meant.
fn check_headers(expected: &Expected, order: &Order, measured: &Profile, headers: &Headers, faults: &mut Vec<String>) {
    let (Some(bext), Some(ixml)) = (&headers.bext, &headers.ixml) else {
        faults.push("the bext or the iXML chunk does not read".into());
        return;
    };
    let identifier = ixml.file_identifier.as_deref().and_then(|text| Uuid::parse_str(text).ok());
    let good = [
        ("the identifier", identifier == Some(expected.identifier)),
        ("the checksum of the audio", ixml.audio_sha256.as_deref() == Some(expected.audio_sha256)),
        ("the title", ixml.project.as_deref() == Some(order.request.title.trim())),
        ("the start time", bext.time_reference == expected.timecode.unwrap_or(0)),
        ("the loudness", !order.profile.loudness_in_header.value || is_loudness(bext.declared_loudness.as_ref(), measured)),
    ];
    faults.extend(good.into_iter().filter(|(_, is_good)| !is_good).map(|(what, _)| format!("{what} in the headers does not read as it was written")));
}

/// Tells whether the integrated loudness of the bext chunk is the measured one, to the hundredth that it can hold.
fn is_loudness(told: Option<&wbs_ingest::DeclaredLoudness>, measured: &Profile) -> bool {
    let fields = loudness_fields(measured);
    let written = i16::from_le_bytes([fields[0], fields[1]]);
    let told = told.and_then(|told| told.integrated).map(|value| (value * 100.0).round() as i16);
    if written == i16::MAX { told.is_none() } else { told == Some(written) }
}

fn check_model(path: &Path, expected: &Expected, faults: &mut Vec<String>) -> Result<(), String> {
    let Some((document, allocation)) = &expected.file.model else { return Ok(()) };
    let wave = WaveFile::open(path)?;
    if wave.document()?.as_ref() != Some(document) || wave.channel_allocation()?.as_ref() != Some(allocation) {
        faults.push("the audio model does not read as it was written".into());
    }
    Ok(())
}

/// Gives why one limit of the loudness target stops the delivery. None: it does not.
fn loudness_fault(limit: &LimitResult, target: &str, accept_warnings: bool) -> Option<String> {
    let measure = &limit.limit.measure;
    let range = |range: &[Option<f64>; 2]| match range {
        [Some(from), Some(to)] => format!("{from} to {to}"),
        [Some(from), None] => format!("at least {from}"),
        [None, Some(to)] => format!("at most {to}"),
        [None, None] => "anything".into(),
    };
    let found = match &limit.reading {
        // It is no pass, and nobody can accept what nobody knows.
        Reading::NotMeasured { reason } => return Some(format!("{measure} was not measured: {reason}")),
        Reading::MinusInfinity { .. } => "minus infinity (silence)".into(),
        Reading::Measured { value, unit } => format!("{value:.2} {unit}"),
    };
    match (limit.outcome, &limit.limit.warn) {
        (Outcome::Pass, _) => None,
        (Outcome::Warn, _) if accept_warnings => None,
        (Outcome::Warn, Some(warn)) => Some(format!("{measure} is {found}: {target} wants {}, and its tolerance ({}) is taken only with accept_warnings", range(&limit.limit.pass), range(warn))),
        _ => Some(format!("{measure} is {found}: {target} wants {}", range(&limit.limit.pass))),
    }
}
