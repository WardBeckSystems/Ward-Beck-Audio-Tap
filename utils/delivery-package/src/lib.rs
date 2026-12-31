// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Delivery packages: recordings and virtual clips, rendered to a declared profile, checked, and put into one folder with a
//! manifest and checksums (WardBeckSystems/WBSps.ca-Site-building-tools#159).
//!
//! ```text
//!   request.rs ► profile.rs ► recordings.rs + wbs-virtual-clips ► render.rs ► .wbs-delivery/<uuid>.unfinished/<file>
//!                                                                    ► check.rs: loudness, layout, headers, audio model
//!                                                                    ► manifest.rs ► read again ► <folder>/<title>/
//! ```
//!
//! - `delivery-profiles.json` has the profiles. Each value says which document it comes from, or that it is a choice of ours.
//! - A check that fails stops the delivery with its reason, and nothing of it stays. The loudness is told, never corrected: a
//!   gain is part of the clip, so a person asks for it there.
//! - The sources are only read. A source must still have the checksum that it was closed with.
//! - A package has its name only after its files were read back from the disk. Until then it is in a hidden folder.
//! - No path, no file name of a source, no rights and no name of a person who did not agree goes into a package. A title and a
//!   role are the words of the person who asks.
//! - Nothing is sent anywhere.
//!
//! Nothing here is for an audio thread: every call waits for the disk.

mod check;
mod depot;
mod header;
mod manifest;
mod profile;
mod recordings;
mod render;
mod request;

#[cfg(test)]
mod tests;

pub use check::{CheckReport, Fault};
pub use depot::{Delivered, Depot, PackageName};
pub use manifest::{verify, DeliveredFile, DeliveredSource, Manifest, Verification, CHECKSUMS_NAME, MANIFEST_NAME, SCHEMA};
pub use profile::{AudioModelRule, Cited, Container, DeliveryProfile, DeliveryProfiles};
pub use recordings::Recordings;
pub use request::{DeliveryRequest, FileKind, FileRequest};

/// Why there is no package.
#[derive(Debug)]
pub enum Failure {
    /// The request makes no sense, or asks for what the profile does not allow.
    Refused(String),
    /// A person stopped it.
    Stopped,
    /// Files were rendered, and at least one did not pass. The report has every fault and every measurement.
    Checks(Box<CheckReport>),
    /// A disk, or a source that changed.
    Failed(String),
}

impl std::fmt::Display for Failure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Failure::Refused(why) | Failure::Failed(why) => formatter.write_str(why),
            Failure::Stopped => formatter.write_str("stopped"),
            Failure::Checks(report) => {
                let faults: Vec<String> = report.faults.iter().map(|fault| format!("{}: {}", fault.file, fault.reason)).collect();
                formatter.write_str(&faults.join("; "))
            }
        }
    }
}

impl std::error::Error for Failure {}

/// Gives a failure of the disk with the name of what it was about.
pub(crate) fn disk_failure(what: &std::path::Path) -> impl Fn(std::io::Error) -> Failure + '_ {
    move |error| Failure::Failed(format!("{}: {error}", what.display()))
}
