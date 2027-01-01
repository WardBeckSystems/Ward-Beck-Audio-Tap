// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The file that names the ARMED programs (XTM (Ward-Beck XTM console) issue 452).
//!
//! A monitor module with SOLO ASSIGN on LOGIC believes the request of a program only while that program is ARMED. The
//! monitor can be another process, so LOGIC says which programs are ARMED in the file `wbs-logic-armed`, in the folder
//! of the MXL (Media eXchange Layer) rings: a counter, then one identifier on each line (crate wbs-rackio, listen.rs).
//! The counter moves each second. A counter that stands still for 3 seconds means that LOGIC does not run: the
//! module then follows the solo by itself.
//!
//! Why a separate file: the LOGIC thread calls one function, and the rule of the text is tested alone.

use std::time::Instant;
use wbs_rackio::listen::{write_control, ArmedPrograms, ARMED_EVERY, ARMED_FILE};

/// What the LOGIC thread keeps between two writes.
#[derive(Default)]
pub(crate) struct Publisher {
    /// What the file says now.
    written: ArmedPrograms,
    /// When the file was last written.
    at: Option<Instant>,
}

impl Publisher {
    /// Gives the next text of the file for the ARMED programs `programs`, or None when the file is still good: the
    /// same programs, and the counter moved less than `ARMED_EVERY` ago.
    fn next(&mut self, programs: Vec<String>, now: Instant) -> Option<String> {
        let due = self.at.is_none_or(|at| now.saturating_duration_since(at) >= ARMED_EVERY);
        if !due && programs == self.written.programs {
            return None;
        }
        self.written = ArmedPrograms { counter: self.written.counter + 1, programs };
        self.at = Some(now);
        Some(self.written.text())
    }

    /// Writes the file when it is due. Why: the LOGIC thread calls it on each pass.
    pub(crate) fn publish(&mut self, programs: Vec<String>) {
        let Some(text) = self.next(programs, Instant::now()) else { return };
        let folder = wbs_mxl::engine().shared_memory_base_folder();
        if let Err(error) = write_control(std::path::Path::new(&folder), ARMED_FILE, &text) {
            wbs_log::warn("logic", &format!("could not write {ARMED_FILE} in {folder}: {error}"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn the_counter_moves_each_second_and_a_new_program_is_written_at_once() {
        let mut publisher = Publisher::default();
        let start = Instant::now();
        assert_eq!(publisher.next(vec!["p1".into()], start).as_deref(), Some("1\np1\n"));
        assert_eq!(publisher.next(vec!["p1".into()], start + Duration::from_millis(500)), None, "still good");
        assert_eq!(publisher.next(vec!["p1".into(), "p2".into()], start + Duration::from_millis(600)).as_deref(), Some("2\np1\np2\n"), "a program that was just ARMED");
        assert_eq!(publisher.next(vec!["p1".into(), "p2".into()], start + Duration::from_millis(1700)).as_deref(), Some("3\np1\np2\n"), "one second later");
        assert_eq!(publisher.next(Vec::new(), start + Duration::from_millis(1800)).as_deref(), Some("4\n"), "no program is ARMED");
    }
}
