// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The work of one process: read the source's pictures with the MXL (Media eXchange Layer) SDK (Software Development Kit), hold them, write the one
//! the order asks for.

use crate::line::{black, pictures, Line};
use crate::{Job, Order, Report, DEFAULT_MEGABYTES};
use std::io::{BufRead, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How often a report goes out.
const REPORT_EVERY: Duration = Duration::from_millis(100);
/// A source with no new picture for this long is said.
const SOURCE_STOOD: Duration = Duration::from_millis(500);

/// The cover flow that is open.
struct Cover {
    flow_id: String,
    reader: mxl::GrainReader,
}

/// Reads a flow's definition in `domain`.
fn definition_of(domain: &str, flow_id: &str) -> Result<serde_json::Value, String> {
    let path = Path::new(domain).join(format!("{flow_id}.mxl-flow")).join("flow_def.json");
    let text = std::fs::read_to_string(&path).map_err(|error| format!("{}: {error}", path.display()))?;
    serde_json::from_str(&text).map_err(|error| error.to_string())
}

/// True when the two definitions describe pictures that have the same bytes.
fn same_pictures(first: &serde_json::Value, second: &serde_json::Value) -> bool {
    ["media_type", "frame_width", "frame_height", "interlace_mode"].iter().all(|name| first[*name] == second[*name])
}

/// Writes one report on the standard output; false when nothing reads it any more.
fn say(report: &Report) -> Result<bool, String> {
    let line = serde_json::to_string(report).map_err(|error| error.to_string())?;
    let mut output = std::io::stdout().lock();
    Ok(writeln!(output, "{line}").and_then(|()| output.flush()).is_ok())
}

/// Reads the orders from the standard input into `order`; sets `ended` when it ends.
fn take_orders(order: Arc<Mutex<Order>>, ended: Arc<AtomicBool>) {
    std::thread::spawn(move || {
        for text in std::io::stdin().lock().lines() {
            let Ok(text) = text else { break };
            match serde_json::from_str(&text) {
                Ok(next) => *order.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = next,
                Err(error) => eprintln!("not an order: {error}"),
            }
        }
        ended.store(true, Ordering::Release);
    });
}

pub fn work(job: &Job) -> Result<(), String> {
    let text = |error: mxl::Error| error.to_string();
    let library = std::env::var("WBS_MXL_SO").ok().filter(|path| !path.is_empty()).unwrap_or_else(|| format!("{}mxl{}", std::env::consts::DLL_PREFIX, std::env::consts::DLL_SUFFIX));
    let instance = mxl::MxlInstance::new(mxl::load_api(&library).map_err(text)?, &job.domain, "").map_err(text)?;
    let source = definition_of(&job.domain, &job.input_flow)?;
    if source["media_type"] != "video/v210" || source["interlace_mode"].as_str().is_some_and(|mode| mode != "progressive") {
        return Err("only progressive video/v210 is delayed".into());
    }
    let numerator = source["grain_rate"]["numerator"].as_u64().ok_or("the source has no grain rate")?.max(1);
    let denominator = source["grain_rate"]["denominator"].as_u64().unwrap_or(1).max(1);
    let picture_seconds = denominator as f64 / numerator as f64;
    let mut definition = source.clone();
    definition["id"] = job.output_flow.clone().into();
    definition["label"] = job.label.clone().into();
    definition["tags"]["urn:x-nmos:tag:grouphint/v1.0"] = serde_json::json!([format!("{}:Video", job.label)]);
    let megabytes = std::env::var("WBS_VIDEO_DELAY_MEGABYTES").ok().and_then(|value| value.trim().parse().ok()).unwrap_or(DEFAULT_MEGABYTES);

    let order = Arc::new(Mutex::new(Order::default()));
    let ended = Arc::new(AtomicBool::new(false));
    take_orders(order.clone(), ended.clone());

    let reader = instance.create_flow_reader(&job.input_flow).map_err(text)?.to_grain_reader().map_err(text)?;
    let (writer, _, _) = instance.create_flow_writer(&definition.to_string(), None).map_err(text)?;
    let writer = writer.to_grain_writer().map_err(text)?;
    let head = || reader.get_runtime_info().map(|runtime| runtime.headIndex);
    let mut next = head().map_err(text)?;

    let mut line = Line::default();
    let mut cover: Option<Cover> = None;
    let mut cover_fault = String::new();
    let mut cover_tried = Instant::now() - Duration::from_secs(10);
    let mut black_picture = Vec::new();
    let mut dumps: Option<u64> = None;
    let mut report = Report { picture_seconds, ..Report::default() };
    let (mut reported_at, mut picture_at) = (Instant::now(), Instant::now());

    while !ended.load(Ordering::Acquire) {
        let now = order.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clone();
        // the DUMP first, before the next picture goes out
        if dumps.is_some_and(|count| count != now.dumps) {
            line.dump(head().map_err(text)?);
        }
        dumps = Some(now.dumps);

        // while no picture goes out, a report goes out all the same
        if reported_at.elapsed() >= REPORT_EVERY {
            reported_at = Instant::now();
            let mut said = report.clone();
            if picture_at.elapsed() >= SOURCE_STOOD {
                said.fault = "NO PICTURE FROM THE SOURCE".into();
                said.shown_seconds = None;
            }
            if !say(&said)? {
                break;
            }
        }

        // a short wait, so that an order is taken and a report goes out while the source stands
        let Ok(grain) = reader.get_complete_grain(next, Duration::from_millis(50)) else {
            // Not written yet, or already gone: go on from the newest one when this program fell behind.
            let newest = head().map_err(text)?;
            if newest > next + 2 {
                next = newest;
            }
            std::thread::sleep(Duration::from_millis(1));
            continue;
        };
        picture_at = Instant::now();
        // the order may have changed during the wait
        let now = order.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clone();
        if dumps.is_some_and(|count| count != now.dumps) {
            line.dump(head().map_err(text)?);
            dumps = Some(now.dumps);
        }
        let length = grain.payload.len();
        let most_pictures = (megabytes.saturating_mul(1024 * 1024) / length.max(1)).max(2);
        // the pictures the sound holds, and a second more
        let wanted = pictures(now.keep_seconds.max(now.delay_seconds.unwrap_or(0.0)), numerator, denominator) + pictures(1.0, numerator, denominator);
        line.set_capacity((wanted as usize + 1).min(most_pictures));
        line.push(next, grain.payload);
        if black_picture.len() != length {
            black_picture = black(length);
        }

        // the cover flow, opened when it is first asked for, tried again each second
        if now.cover.is_empty() || now.cover == "black" {
            cover = None;
            cover_fault.clear();
        } else if cover.as_ref().is_none_or(|open| open.flow_id != now.cover) && cover_tried.elapsed() >= Duration::from_secs(1) {
            cover_tried = Instant::now();
            cover = None;
            let opened = definition_of(&job.domain, &now.cover).and_then(|other| {
                if !same_pictures(&source, &other) {
                    return Err("its size or format is not the source's".into());
                }
                instance.create_flow_reader(&now.cover).map_err(text)?.to_grain_reader().map_err(text)
            });
            match opened {
                Ok(reader) => {
                    cover = Some(Cover { flow_id: now.cover.clone(), reader });
                    cover_fault.clear();
                }
                Err(error) => cover_fault = format!("COVER: {error}"),
            }
        }

        let mut access = writer.open_grain(next).map_err(text)?;
        let payload = access.payload_mut();
        let size = payload.len().min(length);
        let mut shown = None;
        let kind = match now.delay_seconds {
            None => {
                payload[..size].copy_from_slice(&black_picture[..size]);
                "black"
            }
            Some(_) if now.covering && !now.cover.is_empty() => {
                let newest = cover.as_ref().and_then(|open| {
                    let index = open.reader.get_runtime_info().ok()?.headIndex;
                    open.reader.get_complete_grain(index, Duration::ZERO).ok()
                });
                match newest {
                    Some(picture) if picture.payload.len() >= size => {
                        payload[..size].copy_from_slice(&picture.payload[..size]);
                        "cover"
                    }
                    _ => {
                        payload[..size].copy_from_slice(&black_picture[..size]);
                        "black"
                    }
                }
            }
            Some(seconds) => match line.picture(next, pictures(seconds, numerator, denominator)) {
                Some((index, bytes)) => {
                    payload[..size].copy_from_slice(&bytes[..size]);
                    shown = Some((next - index) as f64 * picture_seconds);
                    "programme"
                }
                None => {
                    payload[..size].copy_from_slice(&black_picture[..size]);
                    "black"
                }
            },
        };
        let slices = access.total_slices();
        access.commit(slices).map_err(text)?;
        report.written += 1;
        report.shown_seconds = shown;
        report.picture = kind.into();
        report.most_seconds = (most_pictures - 1) as f64 * picture_seconds;
        report.fault = cover_fault.clone();
        next += 1;
        // each picture is reported as it goes out, so that the delays are compared without lag
        reported_at = Instant::now();
        if !say(&report)? {
            break;
        }
    }
    drop(writer);
    Ok(())
}
