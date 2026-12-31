// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The version stacks and the comparison of two of their members (WardBeckSystems/WBSps.ca-Site-building-tools#158):
//! `/api/catalogue/stacks`. The catalogue has the record and the alignment (wbs_asset_catalogue); the players of recordings
//! (`/api/recording-player`) make the sound.
//!
//! ```text
//! GET  /api/catalogue/stacks                    {stacks: […]}, the last changed one first; &offset= &limit=
//! GET  /api/catalogue/stacks?uuid=<stack>       {uuid, revision, titles, note, current, members: [{uuid, role, note, place, is_current,
//!                                               form, titles, versions}], declared_by_themselves}
//! GET  /api/catalogue/stacks?member=<uuid>      {stacks: […]}: the one that has this recording
//! GET  /api/catalogue/stacks?proposals=1        {count, proposals: [{count, members: [{uuid, stack}], reasons, complete}]}; &offset= &limit=
//! GET  /api/catalogue/stacks?proposals=<uuid>   the same for the group of one recording
//! GET  /api/catalogue/stacks?compare=<stack>&first=<uuid>&second=<uuid>    how the two lie beside each other, and the `clips` for
//!                                               the players; &offset= &by=timecode|place &first_tracks=3,4 &second_tracks=
//! POST /api/catalogue/stacks {"action": "save",    stack: {uuid?, title?, members: [{uuid, role, note?}], current?, note?}, revision?}
//!                            {"action": "end",     uuid, revision?}
//!                            {"action": "place",   uuid, member, sample | null, revision?}
//!                            {"action": "compare", stack, first, second, offset?, by?, first_tracks?, second_tracks?, players?, match?}
//! ```
//! 400: a wrong request. 404: no such stack or member. 409: somebody else changed the stack, or the two cannot be compared,
//! with the reason.
//!
//! **Each of the two is given to its player as a virtual clip of the part that both have.** So sample 0 of one player sounds
//! with sample 0 of the other, both are equally long, and one number moves or loops both.

use crate::{edit, number, store};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use wbs_asset_catalogue::{Comparison, Error, Pair, Result, Side, Stack};
use wbs_plugin::reply::{query_list, query_value};
use wbs_plugin::Reply;
use wbs_virtual_clips::{Clip, Piece, Source, SourceKind};

const PLAYER_ROUTE: &str = "/api/recording-player";
/// What a player of recordings plays: apps/recording-player.
const PLAYER_RATE: i64 = 48_000;
const PLAYER_CHANNELS: usize = 2;
const SECONDS_OF_DAY: i64 = 86_400;

/// The tracks of each of the two. None: all of them, in their order.
type Tracks = [Option<Vec<u16>>; 2];

/// The body of a POST.
#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Save { stack: Stack, revision: Option<i64> },
    End { uuid: String, revision: Option<i64> },
    /// The sample is a `Value`, so that a request that forgot it does not take the place away.
    Place { uuid: String, member: String, sample: Value, revision: Option<i64> },
    Compare {
        stack: String,
        first: String,
        second: String,
        offset: Option<i64>,
        by: Option<wbs_asset_catalogue::AlignedBy>,
        first_tracks: Option<Vec<u16>>,
        second_tracks: Option<Vec<u16>>,
        players: Option<[usize; 2]>,
        #[serde(default, rename = "match")]
        matched: bool,
    },
}

// ── the two sides as clips ───────────────────────────────────────────────────────────────────────────────────────────

/// Gives the tracks of a side that a player gets.
fn tracks_of(side: &Side, named: &Option<Vec<u16>>, key: &str) -> Result<Vec<Option<u16>>> {
    let has = |track: &u16| (1..=side.channels).contains(&i64::from(*track));
    match named {
        Some(tracks) if tracks.is_empty() || tracks.len() > PLAYER_CHANNELS || !tracks.iter().all(has) => {
            Err(Error::Refused(format!("{key} names 1 … {PLAYER_CHANNELS} tracks of the {} of {}; the first is 1", side.channels, side.uuid)))
        }
        Some(tracks) => Ok(tracks.iter().copied().map(Some).collect()),
        None if side.channels > PLAYER_CHANNELS as i64 => Err(Error::Conflict(format!("{} has {} channels and a player has {PLAYER_CHANNELS}: name the tracks with {key}", side.uuid, side.channels))),
        None => Ok((1..=side.channels as u16).map(Some).collect()),
    }
}

/// Gives the record of a clip that is the compared part of this side.
fn clip_of(side: &Side, sample_rate: i64, tracks: Vec<Option<u16>>) -> Result<Value> {
    let wrong = |error: &dyn std::fmt::Display| Error::Conflict(format!("{}: {error}", side.uuid));
    let identifier = side.uuid.parse().map_err(|error| wrong(&error))?;
    let rate = u32::try_from(sample_rate).map_err(|error| wrong(&error))?;
    let place = |sample: i64| u64::try_from(sample).map_err(|error| wrong(&error));
    let mut source = Source::new(SourceKind::Asset, identifier, rate);
    // The player refuses a file with other audio than the one that was registered.
    source.audio_sha256 = side.audio_sha256.clone();
    let clip = Clip {
        // It is never kept: it has the identifier of the recording, so that the player shows which one it plays.
        uuid: identifier,
        name: None,
        sample_rate: rate,
        timecode_origin_samples: side.samples_of_day.map(|start| place((start + side.first_sample) % (SECONDS_OF_DAY * sample_rate))).transpose()?,
        pieces: vec![Piece::new(source, place(side.first_sample)?, place(side.last_sample)?, tracks)],
        other: Default::default(),
    };
    let text = clip.write().map_err(|refusal| wrong(&refusal))?;
    serde_json::from_str(&text).map_err(|error| wrong(&error))
}

/// Gives the clip of each side, or why the players cannot play one of them.
fn clips_of(comparison: &Comparison, tracks: &Tracks) -> Result<[Value; 2]> {
    if comparison.sample_rate != PLAYER_RATE {
        return Err(Error::Conflict(format!("both have {} samples a second and the players have {PLAYER_RATE}: sample rates are not converted", comparison.sample_rate)));
    }
    let clip = |side: &Side, named, key| clip_of(side, comparison.sample_rate, tracks_of(side, named, key)?);
    Ok([clip(&comparison.first, &tracks[0], "first_tracks")?, clip(&comparison.second, &tracks[1], "second_tracks")?])
}

/// Aligns the two and gives their clips.
fn plan(pair: &Pair, tracks: &Tracks) -> Result<(Value, [Value; 2])> {
    let comparison = store()?.compare_in_stack(pair)?;
    let clips = clips_of(&comparison, tracks)?;
    Ok((json!(comparison), clips))
}

// ── the players ──────────────────────────────────────────────────────────────────────────────────────────────────────

/// Gives the answer of the players, or their refusal with its own kind.
fn answer_of(result: Option<wbs_plugin::RouteResult>) -> Result<Value> {
    let (status, body) = match result {
        Some(Ok(Reply::Json(status, body))) => (status, body),
        Some(Err(reason)) => return Err(Error::Storage(format!("the players of recordings: {reason}"))),
        _ => return Err(Error::Storage("the players of recordings do not run".into())),
    };
    let body: Value = serde_json::from_slice(&body).map_err(|error| Error::Storage(format!("the players of recordings: {error}")))?;
    let reason = || body["error"].as_str().unwrap_or("the players of recordings refuse").to_string();
    match status {
        200 => Ok(body),
        400 => Err(Error::Refused(reason())),
        404 => Err(Error::NotFound(reason())),
        409 => Err(Error::Conflict(reason())),
        _ => Err(Error::Storage(reason())),
    }
}

fn order(body: Value) -> Result<Value> {
    answer_of(wbs_plugin::route_post(PLAYER_ROUTE, &body.to_string()))
}

/// Refuses players that sound now: a comparison must not cut off what somebody listens to.
fn check_players(players: [usize; 2]) -> Result<()> {
    if players[0] == players[1] {
        return Err(Error::Refused("players names two players".into()));
    }
    let state = answer_of(wbs_plugin::route_get(PLAYER_ROUTE, ""))?;
    for player in players {
        let known = state["players"].as_array().into_iter().flatten().find(|known| known["player"] == json!(player));
        let known = known.ok_or_else(|| Error::NotFound(format!("there is no player {player}")))?;
        if ["playing", "cueing"].iter().any(|state| known["state"] == *state) {
            return Err(Error::Conflict(format!("player {player} plays now: stop it, or name other players")));
        }
    }
    Ok(())
}

/// Gives the loudness of a player without MATCH, or why it is not known.
fn loudness(state: &Value, player: usize) -> std::result::Result<f64, String> {
    let known = state["players"].as_array().into_iter().flatten().find(|known| known["player"] == json!(player)).map(|known| &known["match"]);
    let Some(matching) = known else { return Err("the player does not tell it".into()) };
    match matching["loudness"].as_f64() {
        Some(loudness) => Ok(loudness - matching["gain_decibels"].as_f64().unwrap_or(0.0)),
        None => Err(matching["reason"].as_str().unwrap_or("it was not measured").to_string()),
    }
}

/// Gives how loud the two are beside each other. The numbers are the stored ones of MATCH: of the whole recording, and not of
/// the part that is compared.
fn level(state: &Value, players: [usize; 2]) -> Value {
    let [first, second] = players.map(|player| loudness(state, player));
    let difference = first.as_ref().ok().zip(second.as_ref().ok()).map(|(first, second)| second - first);
    let louder = difference.and_then(|difference| if difference > 0.0 { Some("second") } else if difference < 0.0 { Some("first") } else { None });
    let not_known: Vec<String> = [("first", &first), ("second", &second)].into_iter().filter_map(|(name, loudness)| loudness.as_ref().err().map(|reason| format!("{name}: {reason}"))).collect();
    json!({"unit": "LUFS", "first": first.ok(), "second": second.ok(), "difference": difference, "louder": louder, "not_known": not_known})
}

/// Loads both clips and puts the two players on the comparison output. Gives the state of the players.
fn load(clips: [Value; 2], players: [usize; 2]) -> Result<Value> {
    let [first, second] = clips;
    order(json!({"action": "load", "player": players[0], "clip": first}))?;
    let both = order(json!({"action": "load", "player": players[1], "clip": second})).and_then(|_| order(json!({"action": "compare", "players": players})));
    if both.is_err() {
        // Half a comparison would look like a whole one.
        let _ = order(json!({"action": "unload", "players": players}));
    }
    both
}

/// Hands the two to the players: loaded, aligned and compared, at rest at the first sample that both have.
fn compare(pair: &Pair, tracks: &Tracks, players: [usize; 2], wants_match: bool) -> Result<Value> {
    let (mut answer, clips) = plan(pair, tracks)?;
    check_players(players)?;
    let state = load(clips, players)?;
    let mut level = level(&state, players);
    // With MATCH on one of them alone, the other one would win or lose by its level.
    let is_possible = level["difference"].is_number();
    let state = order(json!({"action": "match", "on": wants_match && is_possible, "players": players}))?;
    level["match"] = json!({
        "possible": is_possible,
        "on": wants_match && is_possible,
        "equally_loud": state["compare"]["equally_loud"],
        "request": is_possible.then(|| json!({"action": "match", "on": true, "players": players})),
    });
    answer["level"] = level;
    answer["players"] = json!(players);
    answer["player_state"] = state;
    Ok(answer)
}

// ── the routes ───────────────────────────────────────────────────────────────────────────────────────────────────────

/// Reads a list of tracks from the query.
fn query_tracks(query: &str, key: &str) -> Result<Option<Vec<u16>>> {
    let read = |tracks: Vec<String>| tracks.iter().map(|track| track.parse().map_err(|_| Error::Refused(format!("{key} is a list of tracks: 1,2")))).collect();
    query_list(query, key).map(read).transpose()
}

fn read_comparison(stack: String, query: &str) -> Result<Value> {
    let text = |key: &str| query_value(query, key);
    let member = |key: &str| text(key).ok_or_else(|| Error::Refused(format!("{key} is the UUID of a member")));
    let offset = text("offset").map(|text| text.trim().parse().map_err(|_| Error::Refused("offset is a whole number".into()))).transpose()?;
    let by = text("by").map(|by| serde_json::from_value(json!(by)).map_err(|_| Error::Refused("by is timecode or place".into()))).transpose()?;
    let pair = Pair { stack, first: member("first")?, second: member("second")?, offset, by };
    let (mut answer, clips) = plan(&pair, &[query_tracks(query, "first_tracks")?, query_tracks(query, "second_tracks")?])?;
    answer["clips"] = json!(clips);
    Ok(answer)
}

/// Answers GET /api/catalogue/stacks.
pub fn read(query: &str) -> Result<Value> {
    let (offset, limit) = (number(query, "offset", 0)?, number(query, "limit", 50)?);
    if let Some(stack) = query_value(query, "compare") {
        read_comparison(stack, query)
    } else if let Some(uuid) = query_value(query, "uuid") {
        store()?.stack(&uuid)
    } else if let Some(member) = query_value(query, "member") {
        Ok(json!({"stacks": store()?.stacks_with(&member)?}))
    } else if let Some(which) = query_value(query, "proposals") {
        let asset = Some(which.trim()).filter(|which| *which != "1");
        store()?.stack_proposals(asset, offset as usize, limit as usize)
    } else {
        Ok(json!({"stacks": store()?.stacks(offset, limit)?}))
    }
}

/// Does POST /api/catalogue/stacks.
pub fn post(fields: Map<String, Value>) -> Result<Value> {
    let request: Request = serde_json::from_value(Value::Object(fields)).map_err(|error| Error::Refused(error.to_string()))?;
    let (done, answer) = match request {
        Request::Save { stack, revision } => ("save", store()?.save_stack(&stack, &edit("operator", None, revision, None)?)?),
        Request::End { uuid, revision } => ("end", store()?.end_stack(&uuid, &edit("operator", None, revision, None)?).map(|()| json!({"uuid": uuid, "done": true}))?),
        Request::Place { uuid, member, sample, revision } => {
            let sample = serde_json::from_value(sample).map_err(|_| Error::Refused("sample is a whole number, or null".into()))?;
            ("place", store()?.place_in_stack(&uuid, &member, sample, &edit("operator", None, revision, None)?)?)
        }
        Request::Compare { stack, first, second, offset, by, first_tracks, second_tracks, players, matched } => {
            ("compare", compare(&Pair { stack, first, second, offset, by }, &[first_tracks, second_tracks], players.unwrap_or([1, 2]), matched)?)
        }
    };
    // The UUID (Universally Unique Identifier) and not the notes: they can have names.
    wbs_log::information("catalogue", &format!("stack {done} {}", answer["uuid"].as_str().or_else(|| answer["stack"].as_str()).unwrap_or_default()));
    Ok(answer)
}
