// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The controls of the receivers' inserts as parameters of the Tap's registry, so that each control protocol and each
//! control surface reaches them (XTM.WBSps.ca#258).
//!
//! Why a separate file: the declaration is one job, apart from the chains and the POST (lib.rs).
//!
//! An insert is named by its slot, its module and which copy of that module it is in the chain, not by its position:
//! `inserts/<slot>/<module>/<setting>`, and `inserts/<slot>/<module>-2/<setting>` for the second copy. A move in the
//! chain then does not change what a path controls. While the module is not in the chain the value is null, and a
//! write is refused.

use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use wbs_insert_dsp::InsertChains;
use wbs_plugin::params::module_controls::{known, Known};
use wbs_plugin::params::{declare, Parameter};

/// An open range, for a number with no known range: the DSP (Digital Signal Processing) checks the value itself.
const OPEN: f64 = 1e9;

/// Gives the path word of the copy `copy` (from 1) of `module`. Why: a parameter's path is lower case, no dots.
fn slug(module: &str, copy: usize) -> String {
    let word = module.to_ascii_lowercase().replace('.', "-");
    if copy == 1 { word } else { format!("{word}-{copy}") }
}

/// Gives each insert of a chain with its module and copy number, in chain order.
fn copies(chains: &InsertChains, slot: &str) -> Vec<(usize, &'static str, usize)> {
    let mut counts: BTreeMap<&'static str, usize> = BTreeMap::new();
    chains
        .chains
        .get(slot)
        .map(Vec::as_slice)
        .unwrap_or(&[])
        .iter()
        .enumerate()
        .map(|(position, insert)| {
            let copy = counts.entry(insert.module).or_default();
            *copy += 1;
            (position, insert.module, *copy)
        })
        .collect()
}

/// Gives the inserts by slot and module: `{slot: {module: {on, settings}}}`. Why: GET /api/inserts carries it, and the
/// registry reads each value there by a pointer that does not move with the chain.
pub(crate) fn by_module(chains: &InsertChains) -> Value {
    let slots: Map<String, Value> = chains
        .slots
        .iter()
        .map(|slot| {
            let modules: Map<String, Value> = copies(chains, slot)
                .into_iter()
                .map(|(position, module, copy)| {
                    let insert = &chains.chains[slot][position];
                    (slug(module, copy), json!({"on": insert.on, "settings": insert.dsp.settings()}))
                })
                .collect();
            (slot.clone(), Value::Object(modules))
        })
        .collect();
    Value::Object(slots)
}

/// Gives the position in the chain of the copy `copy` of `module`. Why: the POST names an insert by its position.
pub(crate) fn position(chains: &InsertChains, slot: &str, module: &str, copy: usize) -> Result<usize, String> {
    copies(chains, slot)
        .into_iter()
        .find(|(_, name, number)| name.eq_ignore_ascii_case(module) && *number == copy)
        .map(|(position, _, _)| position)
        .ok_or_else(|| format!("{slot} has no {module} insert number {copy}"))
}

/// Gives the parameters of one insert from its settings now (their keys and types).
fn of(slot: &str, module: &str, copy: usize, settings: &Value) -> Vec<Parameter> {
    let word = slug(module, copy);
    let base = format!("inserts/{slot}/{word}");
    let name = format!("{} INSERTS · {}", slot.to_ascii_uppercase(), word.to_ascii_uppercase());
    let address = format!(r#""slot": {}, "module": {}, "copy": {copy}"#, json!(slot), json!(module));
    let mut list = vec![Parameter::boolean("inserts", format!("{base}/on"), format!("{name} · IN"))
        .read("/api/inserts", format!("/by_module/{slot}/{word}/on"))
        .write("/api/inserts", format!(r#"{{{address}, "on": $v}}"#))];
    let Some(settings) = settings.as_object() else { return list };
    for (key, value) in settings {
        let path = format!("{base}/{key}");
        let title = |label: &str| format!("{name} · {label}");
        let plain = key.replace('_', " ").to_ascii_uppercase();
        let write = format!(r#"{{{address}, "settings": {{"{key}": $v}}}}"#);
        let parameter = match known(module, key) {
            Some(Known::Number(label, lowest, highest, unit, step)) => Parameter::number("inserts", path, title(label), lowest, highest, unit, step),
            Some(Known::Options(label, options)) => Parameter::options("inserts", path, title(label), options),
            Some(Known::Switch(label)) => Parameter::boolean("inserts", path, title(label)),
            Some(Known::Action(label)) => {
                list.push(Parameter::action("inserts", path, title(label)).write("/api/inserts", format!(r#"{{{address}, "settings": {{"{key}": true}}}}"#)));
                continue;
            }
            // A reading is read only: it has no range of its own and no write.
            Some(Known::Reading(label, unit)) => {
                list.push(Parameter::number("inserts", path, title(label), -OPEN, OPEN, unit, 0.0).read("/api/inserts", format!("/by_module/{slot}/{word}/settings/{key}")));
                continue;
            }
            None => match value {
                Value::Bool(_) => Parameter::boolean("inserts", path, title(&plain)),
                Value::Number(_) => Parameter::number("inserts", path, title(&plain), -OPEN, OPEN, "", 0.0),
                _ => continue,
            },
        };
        list.push(parameter.read("/api/inserts", format!("/by_module/{slot}/{word}/settings/{key}")).write("/api/inserts", write));
    }
    list
}

/// Gives the parameters of each insert that is in a chain now.
pub(crate) fn all(chains: &InsertChains) -> Vec<Parameter> {
    chains
        .slots
        .iter()
        .flat_map(|slot| {
            copies(chains, slot).into_iter().flat_map(move |(position, module, copy)| of(slot, module, copy, &chains.chains[slot][position].dsp.settings()))
        })
        .collect()
}

/// Declares the parameters of the inserts that are in the chains now (the registry keeps the first declaration of a
/// path). Why: at plug time and after each POST, so that an insert has its parameters as soon as it is added.
pub(crate) fn declare_chains(chains: &InsertChains) {
    declare(all(chains));
}

/// The unit tests of the parameters of the inserts.
#[cfg(test)]
mod tests {
    use super::*;

    /// Makes the two receiver slots with these modules in the `moip` chain.
    fn chains(modules: &[&str]) -> InsertChains {
        let mut chains = InsertChains::new(&crate::SLOTS);
        chains.chains.insert("moip".into(), modules.iter().map(|module| wbs_insert_dsp::InsertSlot::new(module).unwrap()).collect());
        chains
    }

    /// Checks the paths, the ranges, the pointers and the POST bodies, and that a written body reaches the right copy.
    #[test]
    fn each_insert_is_parameters_by_module_and_copy() {
        let mut chains = chains(&["M466", "M462B", "M466"]);
        let list = all(&chains);
        let find = |path: &str| list.iter().find(|parameter| parameter.path == path).unwrap_or_else(|| panic!("no {path}"));
        let threshold = find("inserts/moip/m466-2/comp_thld_db");
        assert_eq!(threshold.kind.range(), Some((-20.0, 0.0)));
        assert_eq!(find("inserts/moip/m462b/lf_hz").kind.range(), Some((30.0, 400.0)));
        let (post, body) = threshold.body(&json!(-6.0)).unwrap();
        assert_eq!((post.as_str(), &body), ("/api/inserts", &json!({"slot": "moip", "module": "M466", "copy": 2, "settings": {"comp_thld_db": -6.0}})));
        crate::apply(&mut chains, body.as_object().unwrap()).unwrap();
        let read = |path: &str| {
            let pointer = &find(path).get.as_ref().unwrap().1;
            json!({"by_module": by_module(&chains)}).pointer(pointer).cloned()
        };
        assert_eq!(read("inserts/moip/m466-2/comp_thld_db"), Some(json!(-6.0)));
        assert_eq!(read("inserts/moip/m466/comp_thld_db"), Some(json!(-10.0)), "the first copy is not changed");
    }

    /// Why: there is no fallback to another insert: a write to a module that is not in the chain is refused.
    #[test]
    fn a_module_that_is_not_in_the_chain_is_refused() {
        let mut chains = chains(&["M466"]);
        let command = json!({"slot": "moip", "module": "M462B", "settings": {"lf_gain_db": 3.0}});
        assert_eq!(crate::apply(&mut chains, command.as_object().unwrap()).unwrap_err(), "moip has no M462B insert number 1");
        assert_eq!(by_module(&chains)["network"], json!({}));
    }
}
