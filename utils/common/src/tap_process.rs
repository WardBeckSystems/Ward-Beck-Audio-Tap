// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Which running processes are a Ward-Beck Audio Tap (Linux).
//!
//! Why: a second start of the Tap may stop a running one, and the NO SOUND prompt offers to stop other Taps. Both must
//! be sure of what they stop, so the rule is in one place.
//!
//! Only what every process of the same user can read is used: the status, the statistics line, the command line and the
//! control group. The installed Tap has file capabilities, so Linux hides its program link, its open files and its
//! environment from its own user too: a rule that needs them would not see the installed Tap.

/// What one process is to the Tap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The supervisor of a split Tap.
    Supervisor,
    /// A Tap that runs as one process.
    Whole,
    /// One bucket process of a split Tap (`--rack`).
    Rack,
    /// The keeper (`--keep`): it starts a Tap again.
    Keeper,
    /// Anything else, also the text screen and the self-test of the same program.
    Other,
}

/// What the operating system says about one process.
#[derive(Clone, Debug, Default)]
pub struct Facts {
    pub process_identifier: u32,
    pub parent: u32,
    /// the command name (at most 15 bytes)
    pub name: String,
    pub arguments: Vec<String>,
    /// the real user number
    pub user: u32,
    /// the start time in clock ticks after the boot: with the process identifier it names one process for ever
    pub start_ticks: u64,
    /// true when the process has ended and waits for its parent to collect it
    pub ended: bool,
}

impl Facts {
    /// Gives what this process is, from its command name and its command line. Why: see the file comment.
    pub fn kind(&self) -> Kind {
        let program = self.arguments.first().map(|first| first.rsplit('/').next().unwrap_or("")).unwrap_or("");
        let has = |words: &[&str]| self.arguments.iter().skip(1).any(|argument| words.contains(&argument.as_str()));
        if !program.starts_with("ward-beck-") {
            return Kind::Other;
        }
        if has(&["--rack"]) {
            let named = ["ward-beck-", "wb-", "tap-"].iter().any(|start| self.name.starts_with(start));
            return if named { Kind::Rack } else { Kind::Other };
        }
        if has(&["--tui", "tui", "--check", "--test", "--self-test", "--abandon", "--teardown", "--stop"]) {
            return Kind::Other;
        }
        let tap_program = program.starts_with("ward-beck-audio-tap");
        if self.name == "wb-supervisor" && (tap_program || program == "ward-beck-supervisor") {
            return Kind::Supervisor;
        }
        if self.name == "ward-beck-audio" && tap_program {
            return if has(&["--keep"]) { Kind::Keeper } else { Kind::Whole };
        }
        Kind::Other
    }

    /// Tells if this process is the first process of a Tap: the supervisor, or the one process.
    pub fn is_tap(&self) -> bool {
        matches!(self.kind(), Kind::Supervisor | Kind::Whole)
    }
}

/// The audio and device programs that a Tap starts, by command name.
///
/// Why one string: the SDP (Session Description Protocol) contract test (host/tests/sdp_paths.rs) takes each such name
/// in quotes as a program that a crate starts.
const HELPERS: &str = "parec pacat pactl pw-cat pw-record pw-loopback avahi-browse avahi-publish bluetoothctl";

/// Tells if the command name is one of the audio and device programs that a Tap starts.
pub fn helper(name: &str) -> bool {
    HELPERS.split(' ').any(|program| program == name)
}

/// Gives the real user number of this process.
pub fn my_user() -> u32 {
    #[cfg(unix)]
    {
        // SAFETY: getuid has no side effects and cannot fail.
        unsafe { libc::getuid() }
    }
    #[cfg(not(unix))]
    0
}

/// Reads one process. None when it is gone.
#[cfg(target_os = "linux")]
pub fn read(process_identifier: u32) -> Option<Facts> {
    let folder = format!("/proc/{process_identifier}");
    let statistics = std::fs::read_to_string(format!("{folder}/stat")).ok()?;
    // The command name is between the first "(" and the last ")": it can hold spaces.
    let open = statistics.find('(')?;
    let close = statistics.rfind(')')?;
    let fields: Vec<&str> = statistics.get(close + 1..)?.split_whitespace().collect();
    let status = std::fs::read_to_string(format!("{folder}/status")).ok()?;
    let user = status.lines().find_map(|line| line.strip_prefix("Uid:"))?.split_whitespace().next()?.parse().ok()?;
    let command_line = std::fs::read(format!("{folder}/cmdline")).unwrap_or_default();
    Some(Facts {
        process_identifier,
        parent: fields.get(1)?.parse().ok()?,
        name: statistics.get(open + 1..close)?.to_string(),
        arguments: command_line.split(|byte| *byte == 0).filter(|part| !part.is_empty()).map(|part| String::from_utf8_lossy(part).into_owned()).collect(),
        user,
        // field 3 of the line is the state, field 22 the start time
        start_ticks: fields.get(19)?.parse().ok()?,
        ended: matches!(fields.first(), Some(&"Z") | Some(&"X")),
    })
}

/// Gives nothing on other operating systems. Why: there is no process table to read this way.
#[cfg(not(target_os = "linux"))]
pub fn read(_process_identifier: u32) -> Option<Facts> {
    None
}

/// Reads every process of the computer.
pub fn all() -> Vec<Facts> {
    let Ok(entries) = std::fs::read_dir("/proc") else { return Vec::new() };
    entries.flatten().filter_map(|entry| read(entry.file_name().to_string_lossy().parse().ok()?)).collect()
}

/// Gives every process below `root` in `processes` (its children, their children, and so on).
pub fn descendants(root: u32, processes: &[Facts]) -> Vec<Facts> {
    let mut found: Vec<Facts> = Vec::new();
    let mut parents = vec![root];
    while let Some(parent) = parents.pop() {
        for process in processes.iter().filter(|process| process.parent == parent && process.process_identifier != root) {
            if found.iter().all(|known| known.process_identifier != process.process_identifier) {
                parents.push(process.process_identifier);
                found.push(process.clone());
            }
        }
    }
    found
}

/// Tells if the process `facts` still runs: the same process identifier with the same start time, not ended.
pub fn runs(facts: &Facts) -> bool {
    read(facts.process_identifier).is_some_and(|now| now.start_ticks == facts.start_ticks && !now.ended)
}

/// The unit tests of the rule.
#[cfg(test)]
mod tests {
    use super::*;

    /// Makes the facts of a test process.
    fn facts(name: &str, arguments: &[&str]) -> Facts {
        Facts { name: name.into(), arguments: arguments.iter().map(|word| word.to_string()).collect(), ..Facts::default() }
    }

    /// Each form of the Tap is known, and nothing that only looks like it.
    #[test]
    fn kinds() {
        assert_eq!(facts("wb-supervisor", &["ward-beck-supervisor"]).kind(), Kind::Supervisor);
        assert_eq!(facts("wb-supervisor", &["/home/a/.local/bin/ward-beck-audio-tap"]).kind(), Kind::Supervisor);
        assert_eq!(facts("ward-beck-audio", &["/home/a/.local/bin/ward-beck-audio-tap", "--headless"]).kind(), Kind::Whole);
        assert_eq!(facts("wb-engine", &["ward-beck-engine", "--rack", "engine"]).kind(), Kind::Rack);
        assert_eq!(facts("ward-beck-ntp", &["ward-beck-ntp", "--rack", "ntp"]).kind(), Kind::Rack);
        assert_eq!(facts("ward-beck-audio", &["ward-beck-audio-tap", "--keep"]).kind(), Kind::Keeper);
        assert_eq!(facts("ward-beck-audio", &["ward-beck-audio-tap", "--tui"]).kind(), Kind::Other);
        assert_eq!(facts("ward-beck-spect", &["ward-beck-spectrolith"]).kind(), Kind::Other);
        assert_eq!(facts("wb-supervisor", &["vim", "ward-beck-audio-tap"]).kind(), Kind::Other);
        assert_eq!(facts("bash", &["ward-beck-audio-tap"]).kind(), Kind::Other);
        // A start that joined a running Tap is no Tap of its own.
        assert_eq!(facts("wb-joined", &["ward-beck-supervisor"]).kind(), Kind::Other);
    }

    /// The descendants go down every level.
    #[test]
    fn every_level_below() {
        let process = |process_identifier, parent| Facts { process_identifier, parent, ..Facts::default() };
        let all = [process(10, 1), process(11, 10), process(12, 11), process(13, 1)];
        let mut below: Vec<u32> = descendants(10, &all).iter().map(|found| found.process_identifier).collect();
        below.sort_unstable();
        assert_eq!(below, [11, 12]);
    }
}
