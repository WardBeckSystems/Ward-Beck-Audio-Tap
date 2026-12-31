// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the positions: their checks, and the times of other programs.

use super::*;
use serde_json::{json, Value};

#[test]
fn a_wrong_position_is_refused_with_its_reason() {
    let at = |more: Value| {
        let mut position = json!({"sample": 480_000, "sample_rate": 48_000});
        position.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        serde_json::from_value::<Position>(position).map_err(|error| error.to_string()).and_then(|position| position.check())
    };
    assert_eq!(at(json!({})), Ok(()));
    assert_eq!(at(json!({"timecode": {"value": "23:59:59;29", "edit_rate": 30, "factor_numerator": 1000, "factor_denominator": 1001, "drop_frame": true}})), Ok(()));
    for (more, reason) in [
        (json!({"sample": -1}), "0 or more"),
        (json!({"sample": 1.5}), "invalid type"),
        (json!({"sample_rate": 25}), "is not from 8000"),
        (json!({"duration_samples": 0}), "1 or more"),
        (json!({"sample": i64::MAX, "duration_samples": 1}), "the end"),
        (json!({"timecode": {"value": "24:00:00:00"}}), "not in the form"),
        (json!({"timecode": {"value": "10:00:00"}}), "not in the form"),
        (json!({"timecode": {"value": "10:00:é0:00"}}), "not in the form"),
        (json!({"timecode": {"value": "10:00:00:25", "edit_rate": 25}}), "has no frame 25"),
        (json!({"timecode": {"value": "10:00:00:00", "edit_rate": 0}}), "is 0"),
        (json!({"end": 3}), "unknown field"),
    ] {
        let result = at(more.clone());
        assert!(result.as_ref().is_err_and(|told| told.contains(reason)), "{more}: {result:?}");
    }
}

/// Reads the position of the only text line in these elements.
fn read(inside: &str) -> Result<Option<Position>, String> {
    let text = format!("<coreMetadata xmlns='urn:ebu:metadata-schema:ebucore'>{inside}</coreMetadata>");
    let document = roxmltree::Document::parse(&text).unwrap();
    let found = find(document.root_element(), &["textLine"]);
    assert_eq!(found.len(), 1, "{inside}");
    let timestamp = children_named(found[0], "timestamp").next();
    Position::read(found[0], timestamp, None, &mut Vec::new())
}

#[test]
fn a_time_of_another_program_is_read_in_samples_or_refused() {
    let units = |rate: &str| read(&format!("<textLine><timestamp><editUnitNumber {rate}>96000</editUnitNumber></timestamp></textLine>"));
    let position = Position { sample: 96_000, sample_rate: 48_000, duration_samples: None, timecode: None };
    assert_eq!(units("editRate='48000'"), Ok(Some(position.clone())));
    assert_eq!(units("editRate='48000' factorNumerator='1' factorDenominator='1'"), Ok(Some(position.clone())));
    for rate in ["", "editRate='25'", "editRate='48000' factorNumerator='1000' factorDenominator='1001'"] {
        assert!(units(rate).is_err_and(|reason| reason.contains("not samples")), "{rate}");
    }
    assert!(read("<textLine><timestamp><normalPlayTime>00:00:02</normalPlayTime></timestamp></textLine>").is_err_and(|reason| reason.contains("not in samples")));
    assert!(read("<textLine><timestamp><timecode>10:00:00:00</timecode></timestamp></textLine>").is_err_and(|reason| reason.contains("only the timecode")));
    assert_eq!(read("<textLine/>"), Ok(None));
    // A part with an end in place of a duration.
    let ended = "<part><textLine/><partStartTime><editUnitNumber editRate='48000'>96000</editUnitNumber></partStartTime><partEndTime><editUnitNumber editRate='48000'>96480</editUnitNumber></partEndTime></part>";
    assert_eq!(read(ended), Ok(Some(Position { duration_samples: Some(480), ..position })));
}
