// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The sample rate: one of those that may come in, and the same everywhere in the file.

use crate::fields::number;
use crate::Limits;
use wbs_ingest::Headers;

pub(crate) fn check(headers: &Headers, limits: &Limits, faults: &mut Vec<String>) {
    let Some(rate) = headers.format.as_ref().map(|format| format.rate_hertz) else { return };
    if !limits.sample_rates.is_empty() && !limits.sample_rates.contains(&rate) {
        faults.push(format!("the sample rate {rate} Hz is not one of those that may come in: {:?}", limits.sample_rates));
    }
    if let Some(told) = number(headers, "SPEED/FILE_SAMPLE_RATE", faults).filter(|told| *told != u64::from(rate)) {
        faults.push(format!("the sample rate is {rate} Hz in the format chunk and {told} Hz in the iXML chunk"));
    }
}
