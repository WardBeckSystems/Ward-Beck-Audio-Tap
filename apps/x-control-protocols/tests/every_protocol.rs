// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Every MXL (Media eXchange Layer) VIDEO plugin (apps/x-*) in every control protocol's tree, each control readable
//! and settable.
//!
//! Why: the user (2026-12-19) asked that every MXL VIDEO plugin publish, by default, all its controls on SMPTE
//! (Society of Motion Picture and Television Engineers) ST 2138 and on every other control protocol of the Tap. See
//! src/lib.rs for how the publishing works; this test plugs every plugin and every protocol into one process, as the
//! host does, and reads each protocol's own tree.
//!
//! One test function: the plugin registry, the parameter registry and the tally store of NMOS (Networked Media Open
//! Specifications) IS-07 are one per process, so the steps must not run side by side.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};
use wbs_ember::tree::Source;
use wbs_plugin::params::{Entry, Kind};

/// Plugs every MXL VIDEO crate and gives the names of the plugins that each one registered (a crate can register
/// more than one: x-encode registers x-encoder, x-monitor-out and x-record).
///
/// Why: the list of video plugins comes from what the crates register, not from a list of names kept by hand.
fn plug_every_video_plugin() -> Vec<(&'static str, Vec<&'static str>)> {
    let crates: [(&str, fn()); 17] = [
        ("x-ptz", wbs_ptz::plug),
        ("x-ccu", wbs_x_ccu::plug),
        ("x-vmix", wbs_x_vmix::plug),
        ("x-vrouter", wbs_x_vrouter::plug),
        ("x-mv", wbs_x_mv::plug),
        ("x-replay", wbs_x_replay::plug),
        ("x-gateways", wbs_x_gateways::plug),
        ("x-conditioning", wbs_x_conditioning::plug),
        ("x-tsig", wbs_x_tsig::plug),
        ("x-gfx", wbs_x_gfx::plug),
        ("x-tally", wbs_x_tally::plug),
        ("x-camera-follow", wbs_x_camera_follow::plug),
        ("x-encode", wbs_x_encode::plug),
        ("x-vmeasure", wbs_x_vmeasure::plug),
        ("x-lighting", wbs_x_lighting::plug),
        ("x-meter-sacn", wbs_x_meter_sacn::plug),
        ("x-player", wbs_x_player::plug),
    ];
    let mut plugged = Vec::new();
    for (crate_name, plug) in crates {
        let before = wbs_plugin::plugins().len();
        plug();
        let names: Vec<&'static str> = wbs_plugin::plugins().into_iter().skip(before).map(|plugin| plugin.name()).collect();
        plugged.push((crate_name, names));
    }
    plugged
}

/// The protocols, in the order of the report's columns.
const PROTOCOLS: [&str; 8] = ["IS-12", "IS-07", "Ember+", "ST2138", "RPC", "OSC", "SNMP", "AES70"];

/// What one protocol carries of one plugin: the parameters found and each problem with a path.
///
/// IS-07 (NMOS-IS-07 parameters.rs) makes a tally of every parameter from the start (user, 2026-12-20): one whose device
/// has not answered yet (a PTZ (Pan-Tilt-Zoom) camera slot with no camera, the replay server's camera 5 … 8, the
/// monitor's channels with no link, a meter with nothing to measure) has the empty value of its type until it does.
#[derive(Default)]
struct Cell {
    found: usize,
    problems: Vec<String>,
}

/// Gives the IS-12 (NMOS device control) device of `plugin` as the IS-12 node builds it (NMOS-IS-12 server.rs
/// sync_devices: one device for each served plugin, its API (Application Programming Interface) blocks from the
/// plugin's own endpoint catalogue, then the
/// registry's parameters of that module). The endpoints come first, so the parameters' object ids (oid) match Ember+'s.
fn is12_device(plugin: &str, parameters: &[Entry]) -> wbs_nmos_model::model::Device {
    let endpoints = wbs_plugin::plugins().into_iter().find(|found| found.name() == plugin).filter(|_| wbs_plugin::endpoints_served(plugin)).map(|found| found.endpoints()).unwrap_or_default();
    let paths: Vec<(&str, bool, bool)> = endpoints.iter().map(|endpoint| (endpoint.path.as_str(), endpoint.get, endpoint.post)).collect();
    let mut device = wbs_nmos_model::model::Device::new(plugin, "uuid", "serial", "version", &paths);
    let of_plugin: Vec<wbs_plugin::params::Parameter> = parameters.iter().map(|entry| entry.param.clone()).collect();
    device.add_parameters(&of_plugin);
    device
}

/// Gives the paths of the parameter objects of an IS-12 device, with their object ids (oid).
fn is12_paths(device: &wbs_nmos_model::model::Device) -> BTreeMap<String, u32> {
    device
        .objects
        .values()
        .filter_map(|object| match &object.kind {
            wbs_nmos_model::model::Kind::Param(parameter) => Some((parameter.path.clone(), object.oid)),
            _ => None,
        })
        .collect()
}

#[test]
fn every_video_plugin_publishes_every_control_on_every_protocol() {
    // A dry run: IS-07 starts its tally thread and no node, nothing opens a port.
    std::env::set_var("WBS_DRY_RUN", "1");
    let plugged = plug_every_video_plugin();
    let video_plugins: Vec<&'static str> = plugged.iter().flat_map(|(_, names)| names.iter().copied()).collect();
    assert!(video_plugins.len() >= 15, "every apps/x-* crate registers its plugin: {plugged:?}");

    // The registry reads every value once (the reader thread of the host does it each 2 s).
    wbs_plugin::params::want();
    wbs_plugin::params::refresh(None);
    wbs_is07::start();

    let every_entry = wbs_plugin::params::all();
    let mut by_plugin: BTreeMap<&str, Vec<Entry>> = BTreeMap::new();
    let mut failures: Vec<String> = Vec::new();

    // A parameter whose module is no plugin's name is in no device (IS-12, Ember+, ST 2138, SNMP (Simple Network Management Protocol) fill a plugin's
    // device by its name).
    let plugin_names: BTreeSet<&str> = wbs_plugin::plugins().into_iter().map(|plugin| plugin.name()).collect();
    for entry in &every_entry {
        if !plugin_names.contains(entry.param.module) {
            failures.push(format!("{}: module {:?} is no plugin's name, so no protocol device holds it", entry.param.path, entry.param.module));
        }
    }
    for plugin in &video_plugins {
        assert!(wbs_plugin::device_served(plugin), "{plugin}: a protocol must make it a device (its name is no protocol's)");
        let of_plugin: Vec<Entry> = every_entry.iter().filter(|entry| entry.param.module == *plugin).cloned().collect();
        if of_plugin.is_empty() {
            failures.push(format!("{plugin}: declares no parameter, so no protocol publishes a control"));
        }
        for entry in &of_plugin {
            let parameter = &entry.param;
            if parameter.kind != Kind::Action && parameter.get.is_none() {
                failures.push(format!("{}: no read, so it has no value (no IS-07 tally, no RPC Get, a blank in Ember+ / ST 2138 / SNMP)", parameter.path));
            }
            if parameter.kind == Kind::Action && parameter.set.is_none() {
                failures.push(format!("{}: an action with no write does nothing", parameter.path));
            }
        }
        by_plugin.insert(plugin, of_plugin);
    }

    // IS-07: wait for the tally thread to publish every parameter, with a value or not (it runs each 100 milliseconds).
    let wanted_tallies: BTreeSet<String> = by_plugin.values().flatten().filter(|entry| entry.param.kind != Kind::Action).map(|entry| entry.param.path.clone()).collect();
    let started = Instant::now();
    let mut tallies: BTreeSet<String> = BTreeSet::new();
    while started.elapsed() < Duration::from_secs(5) {
        tallies = wbs_tally::all().into_iter().map(|tally| tally.path).collect();
        if wanted_tallies.is_subset(&tallies) {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }

    // Ember+: the live tree over the Tap (tap.rs TapSource), as a consumer walks it.
    let ember_source = wbs_ember::tap::TapSource;
    let ember_modules = ember_source.modules();
    let ember_tree = wbs_ember::tree::Tree::new(&ember_source);
    // ST 2138: the live device models (tap.rs).
    let st2138_devices = wbs_st2138::tap::devices();
    // RPC (Remote Procedure Call): the method list (system.listMethods and the face's browser).
    let rpc_methods = wbs_rpc::methods::list();
    let aes70 = wbs_aes70::tree::Tree::new(wbs_plugin::params::served().into_iter().map(|entry| entry.param));
    // SNMP: the transmitted tree; column 8 of wbsIs12ObjectTable is each object's registry path.
    let snmp_texts: BTreeSet<String> = wbs_snmp::current_tree()
        .values()
        .filter_map(|value| match value {
            wbs_snmp::ber::Value::Str(bytes) => Some(String::from_utf8_lossy(bytes).into_owned()),
            _ => None,
        })
        .collect();

    // Two parameters with one RPC name: RPC finds only the first.
    let mut rpc_names: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for entry in wbs_plugin::params::served() {
        rpc_names.entry(wbs_rpc::methods::camel(&entry.param.path)).or_default().push(entry.param.path.clone());
    }

    let mut matrix: BTreeMap<&str, BTreeMap<&str, Cell>> = BTreeMap::new();
    for (plugin, of_plugin) in &by_plugin {
        let row = matrix.entry(plugin).or_default();
        let device = is12_device(plugin, of_plugin);
        let is12 = is12_paths(&device);
        let ember_index = ember_modules.iter().position(|module| module.name == *plugin);
        let st2138 = st2138_devices.iter().find(|device| device.module.name == *plugin);
        for entry in of_plugin {
            let parameter = &entry.param;
            let path = &parameter.path;
            let action = parameter.kind == Kind::Action;
            let mut check = |protocol: &'static str, published: bool, why: &str| {
                let cell = row.entry(protocol).or_default();
                if published {
                    cell.found += 1;
                } else {
                    cell.problems.push(format!("{path}: {why}"));
                }
            };

            // IS-12: a parameter object of the plugin's device.
            check("IS-12", is12.contains_key(path), "no IS-12 object");

            // IS-07: each parameter is a tally, a lamp for a boolean (an action is a key, no tally).
            if !action {
                check("IS-07", tallies.contains(path), "no IS-07 tally");
            }

            // Ember+: the IS-12 object under 1.2.<module>.<oid>, read-write when it has a write.
            let ember_element = match (ember_index, is12.get(path)) {
                (Some(index), Some(oid)) => ember_tree.element(&[1, 2, index as u32 + 1, *oid]),
                _ => None,
            };
            let ember_ok = match &ember_element {
                Some(element) if action => element.kind() == wbs_ember::glow::Kind::Function,
                Some(element) => element.parameter().and_then(|fields| fields.access) == Some(if parameter.set.is_some() { wbs_ember::glow::ACCESS_READ_WRITE } else { wbs_ember::glow::ACCESS_READ }),
                None => false,
            };
            check("Ember+", ember_ok, if ember_element.is_some() { "wrong Ember+ access / kind" } else { "no Ember+ element" });

            // ST 2138: a parameter (or a command for an action) of the plugin's device.
            let st2138_ok = st2138.is_some_and(|device| {
                device.params.values().chain(device.commands.values()).any(|item| match item {
                    wbs_st2138::model::Item::Param(found) | wbs_st2138::model::Item::Action(found) => &found.param.path == path,
                    _ => false,
                })
            });
            check("ST2138", st2138_ok, "no ST 2138 param");

            // RPC: GetX for a read, SetX for a write (FireX for an action), and the name is the parameter's alone.
            let verbs: BTreeSet<&str> = rpc_methods.iter().filter(|method| method["path"] == path.as_str()).filter_map(|method| method["verb"].as_str()).collect();
            let rpc_ok = if action { verbs.contains("Fire") } else { verbs.contains("Get") && (parameter.set.is_none() || verbs.contains("Set")) };
            let unique = rpc_names.get(&wbs_rpc::methods::camel(path)).is_none_or(|paths| paths.len() == 1);
            check("RPC", rpc_ok && unique, if unique { "no RPC Get / Set / Fire" } else { "its RPC name is another parameter's too" });

            // OSC (Open Sound Control): its address /path answers this parameter alone.
            let matched = wbs_osc::tree::matching(&wbs_osc::tree::address(parameter));
            check("OSC", matched.len() == 1 && &matched[0].param.path == path, "no OSC address");

            // AES70: an object of its own, in the block of its module.
            let number = aes70.numbers.get(path);
            let held = number.is_some_and(|number| aes70.modules.get(parameter.module).is_some_and(|block| block.1.contains(number)));
            check("AES70", held, "no AES70 object");

            // SNMP: its path in the IS-12 object table.
            check("SNMP", snmp_texts.contains(path), "no SNMP row");
        }
    }

    // The report: one row for each plugin, the parameters each protocol carries of all it declares.
    let mut report = format!("{:<16}{:>7}", "plugin", "params");
    for protocol in PROTOCOLS {
        report += &format!("{protocol:>9}");
    }
    report += "\n";
    for (plugin, row) in &matrix {
        report += &format!("{:<16}{:>7}", plugin, by_plugin[plugin].len());
        for protocol in PROTOCOLS {
            let cell = row.get(protocol);
            let found = cell.map_or(0, |cell| cell.found);
            let problems = cell.map_or(0, |cell| cell.problems.len());
            let shown = if problems == 0 { format!("{found}") } else { format!("{found}/{}", found + problems) };
            report += &format!("{shown:>9}");
        }
        report += "\n";
        for protocol in PROTOCOLS {
            for problem in row.get(protocol).map(|cell| cell.problems.as_slice()).unwrap_or_default() {
                failures.push(format!("{protocol} {problem}"));
            }
        }
    }
    eprintln!("{report}(n/m: n of m carried)");

    // Each crate's README carries its "Control by a protocol" block, made from the same registry (WBS_WRITE_README=1
    // writes it: `WBS_WRITE_README=1 cargo test -p wbs-x-control-protocols`).
    let write = std::env::var("WBS_WRITE_README").is_ok_and(|value| value == "1");
    for (crate_name, names) in &plugged {
        let readme = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join(crate_name).join("README.md");
        let block = readme_block(names, &every_entry);
        let text = std::fs::read_to_string(&readme).unwrap_or_default();
        let (Some(start), Some(end)) = (text.find(README_START), text.find(README_END)) else {
            failures.push(format!("{}: no {README_START} … {README_END} block", readme.display()));
            continue;
        };
        let now = &text[start..end + README_END.len()];
        if now != block {
            if write {
                std::fs::write(&readme, text.replacen(now, &block, 1)).expect("README written");
            } else {
                failures.push(format!("{}: its protocol block is stale (WBS_WRITE_README=1 cargo test -p wbs-x-control-protocols)", readme.display()));
            }
        }
    }
    assert!(failures.is_empty(), "{} problems:\n{}", failures.len(), failures.join("\n"));
}

/// The first and last lines of a README's protocol block. Why: the test writes and checks only what is between them.
const README_START: &str = "<!-- made:protocols (cargo test -p wbs-x-control-protocols, WBS_WRITE_README=1 writes it) -->";
const README_END: &str = "<!-- /made:protocols -->";

/// Gives a path or a label with each number of a slot as <n> ("ptz/3/pan" → "ptz/<n>/pan", "PTZ CAM 3 · PAN" →
/// "PTZ CAM <n> · PAN"). Why: the README gives one line for the eight cameras, not eight.
fn slotted(text: &str, separator: char) -> String {
    text.split(separator).map(|word| if !word.is_empty() && word.chars().all(|character| character.is_ascii_digit()) { "<n>" } else { word }).collect::<Vec<_>>().join(&separator.to_string())
}

/// Gives a parameter's kind and range as the README shows it.
fn kind_text(kind: &Kind) -> String {
    match kind {
        Kind::Bool => "bool".into(),
        Kind::Number { min, max, unit, step } => format!("number {min} … {max}{}{}", if unit.is_empty() { String::new() } else { format!(" {unit}") }, if *step > 0.0 { format!(", step {step}") } else { String::new() }),
        Kind::Enum(options) if options.len() > 6 => format!("enum: {} … ({} values)", options[..4].join(", "), options.len()),
        Kind::Enum(options) => format!("enum: {}", options.join(", ")),
        Kind::Text => "text".into(),
        Kind::Action => "action".into(),
    }
}

/// Gives the "Control by a protocol" block of a crate whose plugins are `plugins`: how each protocol carries a
/// parameter, then one row for each parameter (the slots of a numbered device in one row).
fn readme_block(plugins: &[&str], every_entry: &[Entry]) -> String {
    let entries: Vec<&Entry> = every_entry.iter().filter(|entry| plugins.contains(&entry.param.module)).collect();
    let example = entries.iter().find(|entry| entry.param.kind != Kind::Action && entry.param.set.is_some()).or(entries.first()).map(|entry| &entry.param);
    let mut block = format!("{README_START}\n## Control by a protocol\n\n");
    block += "Each line below is published by default, with no setting to turn on, on every control protocol of the Tap, with the \
same path on each: NMOS IS-12 (port 9014: an object of the module's device), NMOS IS-07 (port 9013: each value a tally, each \
bool a lamp; every parameter from the start, with the empty value of its type until its device answers), Ember+ (port 9000: under \
`1.2.<module>.<oid>`, the same object ids as IS-12), SMPTE ST 2138 (port 9015, `/api/st2138`), RPC (port 9016: \
`Get…`, `Set…`, `Fire…` for an action), OSC (port 9017: the address `/<path>`) and SNMP (port 161, read only: \
`wbsIs12ObjectTable`).";
    if let Some(parameter) = example {
        let (get, set) = wbs_rpc::methods::names(parameter);
        let names: Vec<String> = [get, set].into_iter().flatten().map(|name| format!("`{name}`")).collect();
        block += &format!(" By RPC, `{}` is {}; by OSC, the address `{}`.", parameter.path, names.join(" and "), wbs_osc::tree::address(parameter));
    }
    block += "\n\nA set (or an action) by a protocol needs that protocol's CONTROL on (on by default in each protocol module; a saved off stays off), \
and only the Full install profile opens the ports to the network (any other profile: 127.0.0.1 only).\n\n";
    block += &format!("Module (device name): {}.\n\n", plugins.iter().map(|plugin| format!("`{plugin}`")).collect::<Vec<_>>().join(", "));
    block += "| Path | Label | Kind | Read | Set | RPC |\n|---|---|---|---|---|---|\n";
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
    let mut rows: Vec<(String, String)> = Vec::new();
    for entry in &entries {
        let parameter = &entry.param;
        let path = slotted(&parameter.path, '/');
        if let Some(count) = seen.get_mut(&path) {
            *count += 1;
            continue;
        }
        seen.insert(path.clone(), 1);
        let (get, set) = wbs_rpc::methods::names(parameter);
        let rpc: Vec<String> = [get, set].into_iter().flatten().map(|name| format!("`{name}`")).collect();
        let row = format!(
            "| `{path}` | {} | {} | {} | {} | {} |",
            slotted(&parameter.label, ' ').replace('|', "\\|"),
            kind_text(&parameter.kind).replace('|', "\\|"),
            if parameter.get.is_some() { "yes" } else { "–" },
            if parameter.set.is_some() { if parameter.on_air { "yes (on air)" } else { "yes" } } else { "–" },
            rpc.join(", ")
        );
        rows.push((path, row));
    }
    for (path, row) in rows {
        let count = seen[&path];
        block += &row;
        if count > 1 {
            // the slots: the RPC names are the first slot's
            block.truncate(block.len() - 2);
            block += &format!(" (first of {count}) |");
        }
        block += "\n";
    }
    block += README_END;
    block
}
