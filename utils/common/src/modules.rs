// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The install choice (Ward-Beck-Audio-Tap#84): which modules this Tap carries. A module that is not chosen is not
//! started: no process, no thread, no poll.
//!
//! Why a separate file: the choice is one job. The host (which processes start, which plugins plug in) and
//! GET /api/version (which views the XTM (Ward-Beck XTM console) hides) ask it.
//!
//! The catalogue is linux/tap-modules.tsv, the table that the installer reads too. The choice is `WBS_MODULES` (names
//! separated by commas), else `"modules"` in `tap.json`; a name is a process of host/racks.toml or a bucket, in any
//! case. No choice, an empty one or `all`: every module, as before.

use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::sync::{Mutex, OnceLock};

/// The catalogue, as the installer has it. Why: one table, so the two cannot differ.
const TABLE: &str = include_str!("../../../linux/tap-modules.tsv");

/// The bucket of the modules that every Tap runs. Why: without them there is no registry, no tally store, no engine and
/// no /api/status for the pages.
const CORE: &str = "CORE";

/// The measured cost of each process at rest (linux/tap-modules-measure.py writes it). Why: the checklist shows what a
/// pick costs.
const COSTS: &str = include_str!("../../../linux/tap-modules-cost.tsv");

/// One row of the catalogue. Why: see the columns in linux/tap-modules.tsv.
#[derive(Debug)]
pub struct Row {
    pub process: &'static str,
    pub bucket: &'static str,
    pub views: Vec<String>,
    pub needs: Vec<&'static str>,
}

/// Gives the rows of the catalogue. Why: the choice and the tests read them.
pub fn table() -> &'static [Row] {
    static ROWS: OnceLock<Vec<Row>> = OnceLock::new();
    ROWS.get_or_init(|| {
        let list = |column: &'static str| column.split(',').filter(|item| !item.is_empty() && *item != "-");
        TABLE
            .lines()
            .filter(|line| !line.starts_with('#'))
            .filter_map(|line| {
                let mut columns = line.split('\t').map(str::trim);
                let (process, bucket, views, needs) = (columns.next()?, columns.next()?, columns.next()?, columns.next()?);
                Some(Row { process, bucket, views: list(views).map(|view| view.replace('_', " ")).collect(), needs: list(needs).collect() })
            })
            .collect()
    })
}

/// What a choice gives. Why: the processes to start, and the views that have nothing behind them.
#[derive(Debug, Default, PartialEq)]
pub struct Choice {
    /// The names asked for. Empty: everything.
    pub asked: Vec<String>,
    /// The processes to run (the core, the chosen ones and what they need). Unused when everything runs.
    processes: BTreeSet<&'static str>,
    /// The views of the XTM to hide.
    pub hidden_views: Vec<String>,
    /// The names that are no process and no bucket.
    pub unknown: Vec<String>,
}

impl Choice {
    /// Tells if this is a choice at all (not everything). Why: /api/version says nothing of a full Tap.
    pub fn limited(&self) -> bool {
        !self.asked.is_empty()
    }

    /// Tells if the process `process` runs. Why: the supervisor starts no other; one process plugs no other.
    pub fn runs(&self, process: &str) -> bool {
        !self.limited() || self.processes.contains(process)
    }

    /// Gives the choice as JSON (JavaScript Object Notation). Why: GET /api/version.
    pub fn json(&self) -> Value {
        json!({"asked": self.asked, "processes": self.processes, "hidden_views": self.hidden_views})
    }
}

/// Gives the old names of the catalogue (its "#was" lines): a name and the names that hold what it held. Why: a choice
/// saved before the XTM (Ward-Beck XTM console) renamed or split a bucket starts the same modules.
fn old_names() -> impl Iterator<Item = (&'static str, &'static str)> {
    TABLE.lines().filter_map(|line| line.strip_prefix("#was\t")?.split_once('\t'))
}

/// Gives the names with each old name replaced by what holds its modules now. Why: GET /api/modules gives the checklist
/// names that its catalogue has.
pub fn current_names(names: &[String]) -> Vec<String> {
    let mut current = Vec::new();
    for name in names {
        match old_names().find(|(old, _)| old.eq_ignore_ascii_case(name)) {
            Some((_, new)) => current.extend(new.split(',').map(String::from)),
            None => current.push(name.clone()),
        }
    }
    current
}

/// Tells which rows one name picks. A name written as the table writes a bucket or a process is that one; in another
/// case it is the bucket of that word, else the process. Why: the bucket FILTERS and the process "filters" share a word,
/// and the process has rows in DYNAMICS, EFFECTS and TIMERS too. The installer reads a name the same way
/// (linux/tap-modules.sh).
fn picks(name: &str) -> impl Fn(&Row) -> bool + '_ {
    let bucket = table().iter().any(|row| row.bucket == name);
    let process = !bucket && name != "-" && table().iter().any(|row| row.process == name);
    let bucket_in_any_case = !bucket && !process && table().iter().any(|row| row.bucket.eq_ignore_ascii_case(name));
    move |row: &Row| {
        if bucket {
            row.bucket == name
        } else if process {
            row.process == name
        } else if bucket_in_any_case {
            row.bucket.eq_ignore_ascii_case(name)
        } else {
            row.process != "-" && row.process.eq_ignore_ascii_case(name)
        }
    }
}

/// Works out the choice from the names asked for. Why: a pure function, so the tests give their own names.
///
/// A name picks the rows of that process or that bucket. Each picked process brings what it needs. A view shows when a
/// picked or needed row has it; a view that no process serves shows with its bucket. The core runs always, but its views
/// show only when asked for.
pub fn choose(names: &[String]) -> Choice {
    let asked: Vec<String> = names.iter().map(|name| name.trim().to_string()).filter(|name| !name.is_empty()).collect();
    if asked.is_empty() || asked.iter().any(|name| name.eq_ignore_ascii_case("all")) {
        return Choice::default();
    }
    let names = current_names(&asked);
    let unknown = names.iter().filter(|name| !table().iter().any(picks(name))).cloned().collect();
    let picked: Vec<&Row> = table().iter().filter(|row| names.iter().any(|name| picks(name)(row))).collect();
    // The processes of the picked rows, then what they need, until nothing is added.
    let wanted: BTreeSet<&'static str> = picked.iter().map(|row| row.process).filter(|process| *process != "-").collect();
    let mut needed: BTreeSet<&'static str> = BTreeSet::new();
    loop {
        let more: Vec<&'static str> = table()
            .iter()
            .filter(|row| wanted.contains(row.process) || needed.contains(row.process))
            .flat_map(|row| row.needs.iter().copied())
            .filter(|process| !wanted.contains(process) && !needed.contains(process))
            .collect();
        if more.is_empty() {
            break;
        }
        needed.extend(more);
    }
    let core = table().iter().filter(|row| row.bucket == CORE).map(|row| row.process);
    let processes: BTreeSet<&'static str> = wanted.iter().chain(needed.iter()).copied().chain(core).collect();
    let buckets: BTreeSet<&str> = picked.iter().map(|row| row.bucket).collect();
    let shows = |row: &Row| {
        picked.iter().any(|kept| std::ptr::eq(*kept, row))
            || needed.contains(row.process)
            || (row.process == "-" && buckets.contains(row.bucket))
    };
    let shown: BTreeSet<&str> = table().iter().filter(|row| shows(row)).flat_map(|row| row.views.iter().map(String::as_str)).collect();
    let hidden: BTreeSet<&str> = table().iter().flat_map(|row| row.views.iter().map(String::as_str)).filter(|view| !shown.contains(view)).collect();
    let hidden_views = hidden.into_iter().map(String::from).collect();
    Choice { asked, processes, hidden_views, unknown }
}

/// Gives the names of `WBS_MODULES`, when it is set. Why: it overrides `tap.json`, so a change there would do nothing.
pub fn environment_names() -> Option<Vec<String>> {
    let text = std::env::var("WBS_MODULES").ok().filter(|text| !text.trim().is_empty())?;
    Some(text.split(',').map(String::from).collect())
}

/// Gives the names asked for: `WBS_MODULES`, else `"modules"` of `tap.json`. Why: see the file comment.
pub fn asked_names() -> Vec<String> {
    if let Some(names) = environment_names() {
        return names;
    }
    let saved = std::fs::read_to_string(crate::profile::config_path()).ok().and_then(|text| serde_json::from_str::<Value>(&text).ok()).unwrap_or_default();
    saved["modules"].as_array().map(|names| names.iter().filter_map(|name| name.as_str().map(String::from)).collect()).unwrap_or_default()
}

/// Saves the names as `"modules"` of `tap.json`; every other key stays. Gives the choice they make, or why not: a name
/// that is no module and no bucket. Why: POST /api/modules; the next start of the processes reads it.
pub fn save(names: &[String]) -> Result<Choice, String> {
    let choice = choose(names);
    if !choice.unknown.is_empty() {
        return Err(format!("no module and no bucket: {}", choice.unknown.join(", ")));
    }
    let path = crate::profile::config_path();
    let mut configuration = crate::profile::Configuration::load(&path);
    configuration.rest.insert("modules".into(), json!(choice.asked));
    configuration.save(&path)?;
    Ok(choice)
}

/// Gives the catalogue as JSON (JavaScript Object Notation): `[{process, bucket, views, needs}]`. Why: the checklist of
/// the XTM (Ward-Beck XTM console) is drawn from the same table as the Tap and the installer.
pub fn catalogue_json() -> Value {
    Value::Array(table().iter().map(|row| json!({"process": row.process, "bucket": row.bucket, "views": row.views, "needs": row.needs})).collect())
}

/// Gives the measured costs as JSON: `{process: {awake_percent, asleep_percent, megabytes}}`. Why: see COSTS.
pub fn costs_json() -> Value {
    let rows = COSTS.lines().filter(|line| !line.starts_with('#')).filter_map(|line| {
        let mut columns = line.split('\t').map(str::trim);
        let process = columns.next()?;
        let mut number = || columns.next().and_then(|text| text.parse::<f64>().ok());
        let (awake, asleep, megabytes) = (number()?, number()?, number()?);
        Some((process.to_string(), json!({"awake_percent": awake, "asleep_percent": asleep, "megabytes": megabytes})))
    });
    Value::Object(rows.collect())
}

/// The environment variable that carries the modules added by later starts to the next image of the supervisor and to
/// its processes.
pub const ADDED_VARIABLE: &str = "WBS_MODULES_ADDED";

/// The modules that later starts of the Tap added to the running choice (host/src/instance.rs).
fn added_list() -> &'static Mutex<Vec<String>> {
    static ADDED: OnceLock<Mutex<Vec<String>>> = OnceLock::new();
    ADDED.get_or_init(|| Mutex::new(std::env::var(ADDED_VARIABLE).unwrap_or_default().split(',').filter(|name| !name.is_empty()).map(String::from).collect()))
}

/// Gives the modules added by later starts, in the form of ADDED_VARIABLE.
pub fn added() -> String {
    added_list().lock().unwrap_or_else(|poisoned| poisoned.into_inner()).join(",")
}

/// Adds modules to the running choice. They stay until the Tap restarts: nothing is saved in tap.json.
pub fn add(names: &[String]) {
    let mut list = added_list().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    for name in names {
        if !list.contains(name) {
            list.push(name.clone());
        }
    }
}

/// Tells if `process` runs: it is in the choice of the start, or a later start added it.
pub fn runs(process: &str) -> bool {
    let added = added_list().lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clone();
    current().runs(process) || (!added.is_empty() && choose(&added).runs(process))
}

/// Gives the choice of this process, read one time at its first use. Why: a change takes a restart of the Tap, so the
/// supervisor and its processes read the same.
pub fn current() -> &'static Choice {
    static CURRENT: OnceLock<Choice> = OnceLock::new();
    CURRENT.get_or_init(|| {
        let choice = choose(&asked_names());
        for name in &choice.unknown {
            wbs_log::warn("modules", &format!("{name:?} is no module and no bucket (linux/tap-modules.tsv): passed over"));
        }
        choice
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A choice saved under a bucket name that the footer no longer has starts what that bucket held.
    #[test]
    fn old_names_keep_their_modules() {
        for (old, held) in [
            ("TIMING", &["ltc", "ntp", "clocks", "timer", "filters"][..]),
            ("CONTROL", &["is04", "midi", "mos", "rpc", "aes70", "streamdeck", "anc"][..]),
            ("Games", &["timer"][..]),
            ("MOIP", &["discovery", "anc", "captions", "ndi", "aoip"][..]),
            ("VIDEO", &["x-vlc", "x-companions", "ptz"][..]),
        ] {
            let choice = choose(&[old.into()]);
            assert!(choice.unknown.is_empty(), "{old}: {:?}", choice.unknown);
            for process in held {
                assert!(choice.runs(process), "{old} runs {process}");
            }
        }
        for (old, new) in old_names() {
            for name in new.split(',') {
                assert!(!table().iter().any(|row| row.bucket.eq_ignore_ascii_case(old)), "{old} is a bucket again");
                assert!(table().iter().any(picks(name)), "{old}: {name} is no module and no bucket");
            }
        }
    }

    /// The support routes (setup, diagnostics, site update, the computer) stay in a Tap of one module.
    #[test]
    fn support_runs_in_every_choice() {
        let choice = choose(&["router".into()]);
        for process in ["computer", "diagnostics", "setup", "siteupdate"] {
            assert!(choice.runs(process), "{process}");
        }
    }

    /// A choice saved as PROCESSING is FILTERS and DYNAMICS.
    #[test]
    fn processing_is_filters_and_dynamics() {
        let (old, new) = (choose(&["PROCESSING".into()]), choose(&["FILTERS".into(), "DYNAMICS".into()]));
        assert!(old.unknown.is_empty() && old.runs("filters"));
        assert_eq!((old.processes, &old.hidden_views), (new.processes, &new.hidden_views));
        // the bucket is not the process of the same word, which shows every rack it runs
        assert!(old.hidden_views.contains(&"reverb".to_string()) && !choose(&["filters".into()]).hidden_views.contains(&"reverb".to_string()));
    }

    /// Chooses from names given as text. Why: shorter tests.
    fn pick(names: &str) -> Choice {
        choose(&names.split(',').map(String::from).collect::<Vec<_>>())
    }

    /// No choice and `all` are everything; a single module brings the core and nothing else.
    #[test]
    fn one_module_brings_the_core_alone() {
        for names in ["", "all", "router,ALL"] {
            assert!(!pick(names).limited() && pick(names).runs("faders"));
        }
        let choice = pick("router");
        let expected: BTreeSet<&str> = ["computer", "diagnostics", "engine", "is07", "patchbay", "router", "setup", "siteupdate", "statebase"].into();
        assert_eq!(choice.processes, expected);
        assert!(!choice.hidden_views.contains(&"routing".to_string()));
        for view in ["faders", "receivers", "reftones", "browser", "vbptz", "loudness"] {
            assert!(choice.hidden_views.contains(&view.to_string()), "{view} is hidden");
        }
    }

    /// A bucket picks its modules and the views with no process; needs are followed to their end.
    #[test]
    fn buckets_and_needs() {
        let inputs = pick("Inputs");
        for process in ["router", "browser", "listen", "hardware", "headphones"] {
            assert!(inputs.runs(process), "{process}");
        }
        assert!(!inputs.runs("coms") && !inputs.hidden_views.contains(&"receivers".to_string()));
        assert!(!pick("ANALYZERS").hidden_views.contains(&"loudness".to_string()));
        let clocks = pick("clocks");
        for process in ["ltc", "aoip", "discovery", "router"] {
            assert!(clocks.runs(process), "{process}");
        }
        assert!(!clocks.hidden_views.contains(&"ltc".to_string()), "a needed module shows");
        assert_eq!(pick("router,nothing").unknown, ["nothing"]);
    }

    /// A wrong name is refused before anything is written, and each cost line names a module of the catalogue.
    #[test]
    fn wrong_names_and_costs() {
        assert!(save(&["router".to_string(), "nothing".to_string()]).unwrap_err().contains("nothing"));
        let costs = costs_json();
        let costs = costs.as_object().expect("an object");
        assert!(costs.contains_key("router"), "the router was measured");
        for process in costs.keys() {
            assert!(table().iter().any(|row| row.process == process), "{process} has a cost and no row");
        }
    }

    /// Every need names a process that has a row.
    #[test]
    fn needs_are_known() {
        for row in table() {
            for need in &row.needs {
                assert!(table().iter().any(|other| other.process == *need), "{} needs {need}", row.process);
            }
        }
        assert!(table().len() > 80);
    }
}
