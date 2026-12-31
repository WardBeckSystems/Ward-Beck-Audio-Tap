// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Makes the files: each clip is planned before the first byte is written, then rendered, measured, and its headers are filled.

use crate::check::{check_file, Expected, Findings};
use crate::header::{channel_names, loudness_fields, Told};
use crate::manifest::{DeliveredFile, DeliveredSource};
use crate::profile::{layout_named, DeliveryProfile};
use crate::recordings::{checksum_text, headers_of, read_blocks, Library};
use crate::request::{read_clip, DeliveryRequest, FileRequest};
use crate::{disk_failure, Failure};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::Path;
use uuid::Uuid;
use wbs_audio_definition_model::{check_strictly, AudioFacts, ChannelAllocation, Document};
use wbs_audio_profile::{profile_file_alone, Layout, Options, Target};
use wbs_virtual_clips::{write_24_bits, Clip, Plan, Renderer};

/// The frames that are rendered at one time.
const FRAMES_AT_ONCE: usize = 1 << 13;

/// A file that can be rendered: everything in it is known but its samples.
pub(crate) struct PlannedFile<'request> {
    pub request: &'request FileRequest,
    pub name: String,
    pub layout: Layout,
    clip: Clip,
    plan: Plan,
    pub model: Option<(Document, ChannelAllocation)>,
}

/// What came of rendering one file.
struct Rendered {
    audio_sha256: String,
    /// The samples that were over full scale and are held there.
    too_loud: u64,
}

/// Makes the audio model that the request declares.
fn model_of(request: &FileRequest, sample_rate: u32, channel_count: u16) -> Result<Option<(Document, ChannelAllocation)>, String> {
    let Some(declaration) = &request.audio_model else { return Ok(None) };
    let undeclared = declaration.undeclared_tracks(channel_count);
    if !undeclared.is_empty() {
        return Err(format!("the audio model does not say what the tracks {undeclared:?} are"));
    }
    let (model, allocation) = declaration.build(AudioFacts { channel_count, sample_rate, bit_depth: 24 })?;
    check_strictly(&model, &allocation, channel_count)?;
    Ok(Some((Document::new(model), allocation)))
}

impl<'request> PlannedFile<'request> {
    fn new(request: &'request FileRequest, name: String, profile: &DeliveryProfile, library: &Library) -> Result<PlannedFile<'request>, String> {
        let layout = layout_named(&request.layout)?;
        let clip = match (&request.clip, request.asset) {
            (Some(record), _) => read_clip(record)?,
            (None, Some(asset)) => library.whole(asset)?,
            (None, None) => return Err("a file has an asset or a clip".into()),
        };
        let plan = Plan::make(&clip, library).map_err(|refusal| refusal.to_string())?;
        if let Some(rate) = profile.sample_rate.as_ref().filter(|rate| rate.value != plan.sample_rate()) {
            return Err(format!("the profile wants {} samples a second and the audio has {}: sample rates are not converted", rate.value, plan.sample_rate()));
        }
        let channel_count = channel_names(layout).len();
        if channel_count != plan.track_count() {
            return Err(format!("the layout {} has {channel_count} channels and the audio has {} tracks: choose the tracks in a clip", request.layout, plan.track_count()));
        }
        let model = model_of(request, plan.sample_rate(), channel_count as u16)?;
        Ok(PlannedFile { request, name, layout, clip, plan, model })
    }

    /// Gives the bytes of the audio.
    fn audio_length(&self) -> u64 {
        self.plan.sample_count() * self.plan.track_count() as u64 * 3
    }

    fn sources(&self) -> Vec<DeliveredSource> {
        self.plan.assets().iter().map(|asset| DeliveredSource { uuid: asset.uuid, audio_sha256: asset.facts.audio_sha256.clone(), clip_had_this_checksum: asset.proven_unchanged }).collect()
    }

    /// Renders the audio into `file`.
    fn render(&self, library: &Library, file: &mut impl Write, stop: &dyn Fn() -> bool) -> Result<Rendered, Failure> {
        let mut renderer = Renderer::new(self.plan.clone(), library, FRAMES_AT_ONCE).map_err(|refusal| Failure::Failed(refusal.to_string()))?;
        let track_count = self.plan.track_count();
        let mut levels = vec![0.0; FRAMES_AT_ONCE * track_count];
        let mut bytes = vec![0u8; levels.len() * 3];
        let (mut checksum, mut too_loud) = (Sha256::new(), 0);
        loop {
            if stop() {
                return Err(Failure::Stopped);
            }
            let frame_count = renderer.render(&mut levels).map_err(|problem| Failure::Failed(format!("recording {} could not be read", problem.asset)))?;
            if frame_count == 0 {
                return Ok(Rendered { audio_sha256: checksum_text(checksum), too_loud });
            }
            let sample_count = frame_count * track_count;
            too_loud += write_24_bits(&levels[..sample_count], &mut bytes[..sample_count * 3]);
            checksum.update(&bytes[..sample_count * 3]);
            file.write_all(&bytes[..sample_count * 3]).map_err(|error| Failure::Failed(format!("{}: {error}", self.name)))?;
        }
    }

    /// Makes the file in `folder`, measures it, fills its headers, and checks it.
    pub fn make(&self, folder: &Path, order: &Order, library: &Library, stop: &dyn Fn() -> bool) -> Result<(DeliveredFile, Findings), Failure> {
        let path = folder.join(&self.name);
        let refuse = |why: String| Failure::Refused(format!("{}: {why}", self.name));
        let sources = self.sources();
        let told = Told {
            identifier: Uuid::now_v7(),
            title: order.request.title.trim(),
            role: self.request.role.trim(),
            layout: self.layout,
            sample_rate: self.plan.sample_rate(),
            sample_count: self.plan.sample_count(),
            timecode: self.clip.timecode_origin_samples,
            source: if let [source] = &sources[..] { Some(source.uuid) } else { None },
            model: self.model.as_ref(),
        };
        let header = told.header().map_err(refuse)?;
        let mut file = BufWriter::with_capacity(1 << 20, File::create_new(&path).map_err(disk_failure(&path))?);
        file.write_all(&header.bytes).map_err(disk_failure(&path))?;
        let rendered = self.render(library, &mut file, stop)?;
        if header.is_padded {
            file.write_all(&[0]).map_err(disk_failure(&path))?;
        }
        let mut file = file.into_inner().map_err(|error| disk_failure(&path)(error.into_error()))?;
        let options = Options { layout: Some(self.layout), target: Some(order.target.clone()), expected_frames: Some(self.plan.sample_count()), ..Options::default() };
        let measured = profile_file_alone(&path, &options).map_err(Failure::Failed)?;
        let mut fill = |at: u64, bytes: &[u8]| file.seek(SeekFrom::Start(at)).and_then(|_| file.write_all(bytes)).map_err(disk_failure(&path));
        if order.profile.loudness_in_header.value {
            fill(header.loudness_at, &loudness_fields(&measured))?;
        }
        fill(header.checksum_at, rendered.audio_sha256.as_bytes())?;
        file.sync_all().map_err(disk_failure(&path))?;
        drop(file);
        let expected = Expected { file: self, audio_sha256: &rendered.audio_sha256, too_loud: rendered.too_loud, identifier: told.identifier, timecode: told.timecode, sample_count: told.sample_count };
        let findings = check_file(&path, &expected, order, &measured).map_err(Failure::Failed)?;
        let (bytes, file_sha256) = whole_checksum(&path).map_err(disk_failure(&path))?;
        let delivered = DeliveredFile {
            name: self.name.clone(),
            uuid: told.identifier,
            role: told.role.into(),
            kind: self.request.kind,
            bytes,
            file_sha256,
            audio_sha256: rendered.audio_sha256,
            sample_rate: told.sample_rate,
            bit_depth: 24,
            sample_count: told.sample_count,
            layout: self.request.layout.clone(),
            channels: channel_names(self.layout),
            timecode_samples: told.timecode,
            has_audio_model: self.model.is_some(),
            sources,
            measured_by: measured.tool.clone(),
            measures: measured.measures.clone(),
            judgement: findings.judgement.clone(),
        };
        Ok((delivered, findings))
    }
}

/// What is the same for all the files of a delivery.
pub(crate) struct Order<'order> {
    pub request: &'order DeliveryRequest,
    pub profile: &'order DeliveryProfile,
    pub target: Target,
}

impl<'order> Order<'order> {
    /// Plans all the files. Gives them with the bytes that they need. An error: the request, or a source.
    pub fn plan(&self, library: &Library) -> Result<(Vec<PlannedFile<'order>>, u64), String> {
        let names = self.request.check(self.profile)?;
        let files = self.request.files.iter().zip(names).map(|(file, name)| PlannedFile::new(file, name, self.profile, library).map_err(|why| format!("{}: {why}", file.role))).collect::<Result<Vec<_>, _>>()?;
        let bytes = files.iter().map(PlannedFile::audio_length).sum();
        Ok((files, bytes))
    }
}

/// Reads a file again and gives its length and the checksum of all of it.
pub(crate) fn whole_checksum(path: &Path) -> std::io::Result<(u64, String)> {
    let mut file = File::open(path)?;
    let length = file.metadata()?.len();
    let mut checksum = Sha256::new();
    read_blocks(&mut file, length, |block| checksum.update(block))?;
    Ok((length, checksum_text(checksum)))
}

/// Reads the headers of a finished file again.
pub(crate) fn finished_headers(path: &Path) -> Result<wbs_ingest::Headers, String> {
    headers_of(path).map(|(_, headers)| headers)
}
