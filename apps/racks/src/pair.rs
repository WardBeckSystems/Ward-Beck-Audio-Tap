// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The A and B settings of an equaliser (XTM (Ward-Beck XTM console) issue 445): two settings of one module, to compare
//! them or to change between them with one key.
//!
//! Why a separate file: the pair is one job, apart from the API (Application Programming Interface) (lib.rs), the
//! store (store.rs) and the audio thread (worker.rs), which each call it.
//!
//! Which modules: the equalisers, `MODELS`. The M418 Crossover has none (it has ways, not one output).
//!
//! What a setting is: all that the module's `settings()` gives (its controls, its input and output stage), and its
//! IN key as `module_in`. Not its source, and not the insert switch of a strip.
//!
//! How it is kept: `Module.insert` is always the setting in use, so that meters, parameters and older pages work as
//! before. `Pair.other` is the other setting, as values only. None: B was never made, and costs nothing.
//!
//! API, POST /api/racks:
//! - `{id, use: "B"}`: the other letter. The first time, B starts as a copy of A, so the sound stays.
//! - `{id, copy_to: "B"}`: writes the setting in use over the other one. The letter in use is refused.
//! - `{id, pair: {in_use: "B", A: {…}, B: {…}}}`: both at once, for a recall. Each is put on what that letter has now.
//!   `"B": null` takes B away (not while B is in use).
//! - An entry of GET /api/racks has `pair: {in_use, made, same}`. The values of the other setting are not there: the
//!   pages read that answer ten times a second.
//! - GET /api/racks/pairs gives both settings in full, for each module that has a B and for every M462P (a snapshot
//!   keeps its 32 bands from here).
//!
//! No click: the new setting is a new DSP (Digital Signal Processing) insert, made before the module's lock is taken,
//! then the two are changed. The old insert becomes `Leaving`. The audio thread runs both on the same block: for
//! `SETTLE_SECONDS` only the old one is heard, while the filters of the new one settle, then `FADE_SECONDS` of
//! crossfade. A press back in that time changes the two again and turns the fade round. With no source, or with both
//! settings out, the change is direct.

use crate::{model_of, Module, Shared};
use serde_json::{json, Map, Value};
use std::sync::Mutex;
use wbs_insert_dsp::InsertSlot;
use wbs_rackio::lock;

/// The models that have an A and a B: the equalisers.
pub(crate) const MODELS: [&str; 10] = ["M402B", "M402G", "M462", "M462A", "M462B", "M462D", "M462N", "M462P", "M462S", "M462T"];
/// The model whose settings are lists (32 bands): GET /api/racks/pairs always lists it, also with no B.
const LISTED_ALWAYS: &str = "M462P";
/// The key of the IN key in a setting. No equaliser has a control of this name (a test checks it; `on` is the list of
/// the band keys of the M462P).
const IN_KEY: &str = "module_in";
/// The time with only the old setting heard, while the filters of the new one settle.
const SETTLE_SECONDS: f64 = 0.040;
/// The time of the crossfade after that.
const FADE_SECONDS: f64 = 0.020;

/// One setting: the values of `settings()`, and the IN key.
pub(crate) type Setting = Map<String, Value>;

/// Tells if the module `id` has an A and a B.
pub(crate) fn has_pair(id: &str) -> bool {
    MODELS.contains(&model_of(id))
}

/// The letter of a setting.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(crate) enum Letter {
    #[default]
    A,
    B,
}

impl Letter {
    /// Gives the letter as the API writes it.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Letter::A => "A",
            Letter::B => "B",
        }
    }

    /// Gives the other letter.
    fn other(self) -> Letter {
        match self {
            Letter::A => Letter::B,
            Letter::B => Letter::A,
        }
    }

    /// Reads a letter of the API ("A", "B", also in lower case). None: another value.
    pub(crate) fn read(value: &Value) -> Option<Letter> {
        match value.as_str()?.trim() {
            "A" | "a" => Some(Letter::A),
            "B" | "b" => Some(Letter::B),
            _ => None,
        }
    }
}

/// The pair of a module: the letter in use, and the other setting when it was made.
#[derive(Default)]
pub(crate) struct Pair {
    pub(crate) in_use: Letter,
    pub(crate) other: Option<Setting>,
}

/// The insert that was in use before the last change, while it is still heard.
pub(crate) struct Leaving {
    pub(crate) insert: InsertSlot,
    /// The frames since the change.
    elapsed_frames: usize,
    /// The frames of the two times at the rate of the source. None: the audio thread did not run it yet.
    spans: Option<(usize, usize)>,
    /// Set when nothing of it is heard any more. The audio thread frees nothing: a route takes it away later.
    over: bool,
}

impl Leaving {
    fn new(insert: InsertSlot) -> Leaving {
        Leaving { insert, elapsed_frames: 0, spans: None, over: false }
    }

    /// Tells if nothing of it is heard any more.
    pub(crate) fn is_over(&self) -> bool {
        self.over
    }

    /// Turns the fade round, after the two inserts changed places again: what was heard stays heard.
    fn turn_round(&mut self) {
        match self.spans {
            // in the crossfade: the weight of the one that comes is what the weight of the one that left was
            Some((settle, fade)) if self.elapsed_frames > settle => self.elapsed_frames = (2 * settle + fade).saturating_sub(self.elapsed_frames),
            // only the old one was heard so far, and it is in use again: nothing is left to fade
            _ => self.over = true,
        }
    }

    /// Mixes one block: `heard` holds the output of the setting in use and gets what goes out, `old` holds the output of
    /// this insert. It allocates nothing.
    pub(crate) fn blend(&mut self, rate: u32, heard: &mut [Vec<f32>], old: &[Vec<f32>]) {
        let (settle, fade) = *self.spans.get_or_insert(((f64::from(rate) * SETTLE_SECONDS) as usize, ((f64::from(rate) * FADE_SECONDS) as usize).max(1)));
        let frame_count = heard.first().map_or(0, Vec::len);
        for (new_channel, old_channel) in heard.iter_mut().zip(old) {
            for (frame_index, (new_sample, old_sample)) in new_channel.iter_mut().zip(old_channel).enumerate() {
                let place = self.elapsed_frames + frame_index;
                if place < settle {
                    *new_sample = *old_sample;
                } else if place < settle + fade {
                    let weight = (place - settle) as f32 / fade as f32;
                    *new_sample = *old_sample + (*new_sample - *old_sample) * weight;
                }
            }
        }
        self.elapsed_frames += frame_count;
        self.over = self.elapsed_frames >= settle + fade;
    }
}

/// Gives the setting that `insert` has now.
pub(crate) fn setting_of(insert: &InsertSlot) -> Setting {
    let mut setting = insert.dsp.settings().as_object().cloned().unwrap_or_default();
    setting.insert(IN_KEY.into(), json!(insert.on));
    setting
}

/// Puts the values of `setting` on `insert`. A value that the DSP refuses is an error.
fn put(insert: &mut InsertSlot, setting: &Setting) -> Result<(), String> {
    let mut controls = setting.clone();
    if let Some(on) = controls.remove(IN_KEY) {
        insert.on = wbs_values::is_switched_on(&on);
    }
    insert.dsp.set(&controls)
}

/// Makes a new insert of `model` with `setting`. Why: a change of letter needs an insert that the audio thread does
/// not have, so that the one that is heard is not touched.
fn made(model: &str, setting: &Setting) -> Result<InsertSlot, String> {
    let mut insert = InsertSlot::new(model).ok_or("no such model")?;
    put(&mut insert, setting)?;
    Ok(insert)
}

/// Gives what GET /api/racks tells of the pair of a module of `model`, from its setting in use. None: the model has
/// no pair.
pub(crate) fn told(pair: &Pair, model: &str, settings: &Value, on: bool) -> Option<Value> {
    if !MODELS.contains(&model) {
        return None;
    }
    let same = pair.other.as_ref().is_some_and(|other| {
        other.get(IN_KEY).is_some_and(|other_on| wbs_values::is_switched_on(other_on) == on)
            && settings.as_object().is_some_and(|in_use| in_use.len() + 1 == other.len() && in_use.iter().all(|(key, value)| other.get(key) == Some(value)))
    });
    Some(json!({"in_use": pair.in_use.name(), "made": pair.other.is_some(), "same": same}))
}

/// Takes away the insert that left, when nothing of it is heard any more (or when no thread runs it). The caller drops
/// it after the module's lock. Why: the audio thread must free nothing.
pub(crate) fn retire(module: &mut Module) -> Option<Leaving> {
    if module.leaving.as_ref().is_some_and(|leaving| leaving.is_over() || module.stop.is_none()) {
        return module.leaving.take();
    }
    None
}

/// What a change took out of the module. It is dropped after the module's lock.
type Gone = (Option<InsertSlot>, Option<Leaving>);

/// Puts `new` in use as `letter`, under the module's lock. The insert that was in use is heard until the fade is over.
fn change(module: &mut Module, mut new: InsertSlot, letter: Letter) -> Gone {
    let old_setting = setting_of(&module.insert);
    let wanted = setting_of(&new);
    let gone = match module.leaving.take() {
        // A press back: the insert that leaves has the wanted setting, and its filters are warm.
        Some(mut leaving) if !leaving.is_over() && setting_of(&leaving.insert) == wanted => {
            std::mem::swap(&mut module.insert, &mut leaving.insert);
            leaving.turn_round();
            module.leaving = Some(leaving);
            (Some(new), None)
        }
        earlier => {
            std::mem::swap(&mut module.insert, &mut new);
            // (`new` is now the insert that was in use.) Direct with no running thread, or with both settings out.
            if module.stop.is_some() && (new.on || module.insert.on) {
                module.leaving = Some(Leaving::new(new));
                (None, earlier)
            } else {
                (Some(new), earlier)
            }
        }
    };
    module.pair = Pair { in_use: letter, other: Some(old_setting) };
    gone
}

/// One change of a pair at a time. Why: a change reads the module, makes an insert with no lock, then changes the two.
static CHANGING: Mutex<()> = Mutex::new(());

/// Puts the setting of `letter` in use. The first time, B is a copy of A: only the letter changes.
fn use_letter(id: &str, module: &Shared, letter: Letter) -> Result<(), String> {
    let _one = lock(&CHANGING);
    let (other, model) = {
        let mut locked = lock(module);
        if locked.pair.in_use == letter {
            return Ok(());
        }
        let Some(other) = locked.pair.other.clone() else {
            locked.pair = Pair { in_use: letter, other: Some(setting_of(&locked.insert)) };
            wbs_log::information("racks", &format!("{id}: {} made, a copy of {}", letter.name(), letter.other().name()));
            return Ok(());
        };
        (other, locked.insert.module)
    };
    let new = made(model, &other).map_err(|error| format!("{id}: {error}"))?;
    let gone = change(&mut lock(module), new, letter);
    drop(gone);
    wbs_log::information("racks", &format!("{id}: {} in use", letter.name()));
    Ok(())
}

/// Writes the setting in use over the other one, which is `letter`.
fn copy_to(id: &str, module: &Shared, letter: Letter) -> Result<(), String> {
    let _one = lock(&CHANGING);
    let mut locked = lock(module);
    if locked.pair.in_use == letter {
        return Err(format!("{id}: {} is in use; copy_to names the other letter, {}", letter.name(), letter.other().name()));
    }
    locked.pair.other = Some(setting_of(&locked.insert));
    drop(locked);
    wbs_log::information("racks", &format!("{id}: {} copied to {}", letter.other().name(), letter.name()));
    Ok(())
}

/// Gives the setting that a letter gets from `wanted`, put on `base`, as the DSP gives it back.
fn merged(id: &str, model: &str, base: &Setting, wanted: &Setting) -> Result<Setting, String> {
    let mut insert = made(model, base).map_err(|error| format!("{id}: {error}"))?;
    put(&mut insert, wanted).map_err(|error| format!("{id}: {error}"))?;
    Ok(setting_of(&insert))
}

/// Sets both settings and the letter in use at once (a recall).
fn set_both(id: &str, module: &Shared, wanted: &Map<String, Value>) -> Result<(), String> {
    let _one = lock(&CHANGING);
    let (in_use_now, current, other_now, model) = {
        let locked = lock(module);
        (locked.pair.in_use, setting_of(&locked.insert), locked.pair.other.clone(), locked.insert.module)
    };
    let letter = match wanted.get("in_use") {
        None => in_use_now,
        Some(value) => Letter::read(value).ok_or_else(|| format!("{id}: pair.in_use is A or B"))?,
    };
    // what each letter has now ([A, B]); the letter in use always has a setting
    let mut settings = match in_use_now {
        Letter::A => [Some(current.clone()), other_now],
        Letter::B => [other_now, Some(current.clone())],
    };
    for (place, name) in ["A", "B"].into_iter().enumerate() {
        match wanted.get(name) {
            None => {}
            Some(Value::Null) if name == "B" && letter == Letter::A => settings[place] = None,
            Some(Value::Null) => return Err(format!("{id}: {name} cannot be taken away: {}", if name == "A" { "A is the first setting" } else { "it is to be in use" })),
            Some(Value::Object(values)) => settings[place] = Some(merged(id, model, settings[place].as_ref().unwrap_or(&current), values)?),
            Some(_) => return Err(format!("{id}: pair.{name} is an object of settings, or null")),
        }
    }
    let [first, second] = settings;
    let (mine, other) = match letter {
        Letter::A => (first, second),
        Letter::B => (second, first),
    };
    // B in use, never made: a copy of A, as `use` does
    let mine = mine.or_else(|| other.clone()).unwrap_or_else(|| current.clone());
    if letter == in_use_now && mine == current {
        lock(module).pair.other = other;
        return Ok(());
    }
    let new = made(model, &mine).map_err(|error| format!("{id}: {error}"))?;
    let gone = {
        let mut locked = lock(module);
        let gone = change(&mut locked, new, letter);
        locked.pair.other = other;
        gone
    };
    drop(gone);
    wbs_log::information("racks", &format!("{id}: both settings set, {} in use", letter.name()));
    Ok(())
}

/// Does the pair's part of one POST /api/racks (`use`, `copy_to`, `pair`).
pub(crate) fn post(id: &str, module: &Shared, fields: &Map<String, Value>) -> Result<(), String> {
    if !["use", "copy_to", "pair"].iter().any(|key| fields.contains_key(*key)) {
        return Ok(());
    }
    if !has_pair(id) {
        return Err(format!("{id} has no A and B settings (the equalisers have: {})", MODELS.join(", ")));
    }
    if let Some(Value::Object(wanted)) = fields.get("pair") {
        set_both(id, module, wanted)?;
    } else if fields.contains_key("pair") {
        return Err(format!("{id}: pair is an object: in_use, A, B"));
    }
    if let Some(requested) = fields.get("copy_to") {
        copy_to(id, module, Letter::read(requested).ok_or_else(|| format!("{id}: copy_to is A or B"))?)?;
    }
    if let Some(requested) = fields.get("use") {
        use_letter(id, module, Letter::read(requested).ok_or_else(|| format!("{id}: use is A or B"))?)?;
    }
    Ok(())
}

/// Gives the pair as racks.json keeps it. None: B was never made (the file is then as an older Tap writes it).
pub(crate) fn saved(pair: &Pair) -> Option<Value> {
    pair.other.as_ref().map(|other| json!({"in_use": pair.in_use.name(), "other": other}))
}

/// Takes the pair of racks.json, after the module got its setting in use. A setting that the DSP refuses is left out
/// (the module then has one setting, the one in use, as letter A).
pub(crate) fn restore(module: &mut Module, saved: &Value) {
    let Some(Value::Object(other)) = saved.get("other") else { return };
    let Ok(insert) = made(module.insert.module, other) else { return };
    module.pair = Pair { in_use: saved.get("in_use").and_then(Letter::read).unwrap_or_default(), other: Some(setting_of(&insert)) };
}

/// Gives GET /api/racks/pairs: both settings in full of each module that has a B, and of every M462P.
///
/// Why: a snapshot stores both settings, and the 32 bands of an M462P, which are lists and so no parameters.
pub fn pairs() -> Value {
    let mut pairs = Map::new();
    for (id, module) in crate::all_modules() {
        if !has_pair(&id) {
            continue;
        }
        let (in_use, current, other) = {
            let locked = lock(&module);
            if locked.pair.other.is_none() && locked.insert.module != LISTED_ALWAYS {
                continue;
            }
            (locked.pair.in_use, setting_of(&locked.insert), locked.pair.other.clone())
        };
        let (first, second) = match in_use {
            Letter::A => (Some(current), other),
            Letter::B => (other, Some(current)),
        };
        pairs.insert(id.clone(), json!({"path": format!("racks/{}", crate::params::slug(&id)), "in_use": in_use.name(), "A": first, "B": second}));
    }
    json!({"pairs": pairs})
}

#[cfg(test)]
mod tests;
