// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The hand-over to the publication history of the asset catalogue (WardBeckSystems/WBSps.ca-Site-building-tools#187), only by
//! its public function `Store::add`.
//!
//! A play is a publication only when somebody declared which service the output is. An output without a declaration hands
//! nothing over, and is named in the answer. An airing goes over once: the identifier of the event is that of the airing.

use crate::airing::Aired;
use crate::local_time::{BroadcastDay, LocalTime};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;
use wbs_asset_catalogue::{Edit, Source, Store};
use wbs_broadcast_log::AiredStatus;

const DATA_TYPE: &str = "publication_history";

/// Where an output is heard, as a person declared it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Outlet {
    /// The station.
    pub service: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<String>,
}

/// An airing that the catalogue did not take.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct NotTaken {
    pub airing: Uuid,
    pub item: String,
    pub reason: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct HandedOver {
    pub added: Vec<Uuid>,
    /// These went over before.
    pub there_already: u64,
    pub not_taken: Vec<NotTaken>,
    /// The outputs that have airings and no declared service.
    pub not_declared: BTreeSet<String>,
}

fn event_identifier(airing: &Aired) -> String {
    format!("urn:uuid:{}", airing.airing)
}

/// Gives the publication event of an airing.
fn event_of(airing: &Aired, outlet: &Outlet, day: &BroadcastDay) -> Option<Value> {
    let start = LocalTime::parse(&airing.started_at)?;
    let seconds = airing.played_samples? as f64 / f64::from(airing.sample_rate.filter(|rate| *rate > 0)?);
    let mut event = json!({
        "event_id": event_identifier(airing),
        "date": start.date(),
        "time": start.time_with_distance(),
        "duration": format!("PT{seconds:.3}S"),
        "schedule_date": day.date,
        "service": {"name": outlet.service},
    });
    if let Some(channel) = &outlet.channel {
        event["channel"] = json!({"name": channel});
    }
    if airing.status == AiredStatus::CutShort {
        event["note"] = json!(format!("cut short: {}", airing.reason.as_deref().unwrap_or("no reason is known")));
    }
    Some(event)
}

/// Adds one event. Ok(false): it is there already.
fn add(store: &Store, asset: Uuid, event: &Value) -> Result<bool, String> {
    let asset = asset.to_string();
    let known = store.asset(&asset).map_err(|error| error.to_string())?;
    let is_there = known["entries"][DATA_TYPE].as_array().into_iter().flatten().any(|entry| entry["value"]["event_id"] == event["event_id"]);
    if is_there {
        return Ok(false);
    }
    // The Tap counted it itself; the reference says where the proof is.
    let source = Source { reference: Some("as-run log".into()), ..Source::of("measurement") };
    store.add(&asset, DATA_TYPE, event, &Edit::by_system(source)).map(|_| true).map_err(|error| error.to_string())
}

/// Hands the finished airings of `day` to the catalogue. `outlets`: the declared outputs.
pub fn hand_over(store: &Store, airings: &[Aired], day: &BroadcastDay, outlets: &BTreeMap<String, Outlet>) -> HandedOver {
    let mut answer = HandedOver::default();
    for airing in airings.iter().filter(|airing| airing.status != AiredStatus::NotPlayed) {
        let Some(outlet) = outlets.get(&airing.output) else {
            answer.not_declared.insert(airing.output.clone());
            continue;
        };
        let result = match (airing.identity.asset, event_of(airing, outlet, day)) {
            _ if airing.is_open => Err("it has no end yet".to_string()),
            (None, _) => Err("the file has no UUID (Universally Unique Identifier), so the catalogue does not know it".into()),
            (_, None) => Err("its length is not known".into()),
            (Some(asset), Some(event)) => add(store, asset, &event),
        };
        match result {
            Ok(true) => answer.added.push(airing.airing),
            Ok(false) => answer.there_already += 1,
            Err(reason) => answer.not_taken.push(NotTaken { airing: airing.airing, item: airing.item.clone(), reason }),
        }
    }
    answer
}
