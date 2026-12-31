// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Storage tiers (WardBeckSystems/WBSps.ca-Site-building-tools#148): recordings go from a fast disk to a slower or a cheaper place
//! and come back, and an address finds them wherever they are.
//!
//! ```text
//!   old place (only read) ► tier/.wbs-moving/<move>/*.partial ► on the disk ► read again: SHA-256 and audio checksum
//!                         ► tier/<asset>/ (one rename for all files) ► the catalogue has the new place
//!                         ► the old copy stays, or (when the owner has switched it on) removal.rs
//! ```
//!
//! - A tier is data: a name, how fast it is, a folder, whether it is always there, and how full it may get. There is none until a
//!   person makes one.
//! - `shelf.rs`: where a tier keeps files. `Shelf` is the place where another kind of store could be added; a folder is the only one,
//!   and nothing here talks to a network service.
//! - `belongings.rs`: the files that go with a recording. `reading.rs`: the checksums. `in_use.rs`: does somebody have a file open?
//! - `mover.rs`: one move after the other. `removal.rs`: the old copy goes, the only file here that takes away a recording.
//! - `plan.rs`: what the rules for the states would move, and why. `whereabouts.rs`: which tier has an asset, and is it connected?
//!
//! At each moment one complete checked copy is there: the old one until the new one was read back from the disk, and the new one is
//! read once more before the old one goes. After a crash the next start goes on from what is on the disks.
//!
//! Everything here waits for a disk: never call it on an audio thread.

mod belongings;
mod in_use;
mod mover;
mod plan;
mod reading;
mod removal;
mod shelf;
mod whereabouts;

pub use mover::{Guard, Mover, Moved, Step};
pub use plan::{Plan, Planned};
pub use shelf::{make_mark, shelf_of, FolderShelf, Room, Shelf, MARK_NAME};
pub use whereabouts::{away, fastest_first, tier_of, Away};

#[cfg(test)]
mod tests;
