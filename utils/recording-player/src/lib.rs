// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Plays finished recordings and virtual clips from a chosen sample. The base of matched audition, of version comparison
//! and of clips by pointer (WardBeckSystems/WBSps.ca-Site-building-tools#155, #158 and #160).
//!
//! ```text
//!   control (any thread)          reading thread, one for each player         audio thread, one for all players
//!   Bank: load, play, seek …  ──► file ► wave.rs ► Renderer ► stream.rs  ──►  AudioSide::pass ► Output (the flows)
//!                             ─────────────── orders (mail.rs) ───────────►
//! ```
//!
//! - **The audio thread** opens no file and allocates nothing. It only tries the lock of the mail: when another thread
//!   holds it, the orders wait for the next pass.
//! - **Late data is silence, and is counted.** Each piece of audio in memory carries its place. The audio thread takes a
//!   piece only when it is the one that is due, so it can never give old audio. The place goes on with the clock, so
//!   players that started together stay together.
//! - **A start is exact.** The first sample that is heard is the one that was asked for, at one sample of the media clock.
//!   Players that start together start at the same one.
//! - **Nothing is guessed.** A recording that is not finished, that changed, that has another sample rate than the bus or
//!   more tracks than the player has channels is refused, with the reason.
//! - A recording is only read. A gain is for the flow alone.
//!
//! A recording is named by its UUID (Universally Unique Identifier). A frame is one sample of every channel.

mod audio;
mod bank;
mod library;
mod mail;
mod matching;
mod reading;
mod status;
mod stream;
mod wave;

pub use audio::{AudioSide, Output};
pub use bank::{Bank, Loop, Settings};
pub use library::{Refused, Request, What};
pub use status::{BankStatus, CompareStatus, MatchStatus, PlayerStatus};

/// The sample rate of the bus, hertz. A recording at another rate is refused: nothing is converted here.
pub const BUS_RATE: u32 = 48_000;
/// The most players of a bank, and the most channels of a player.
pub const MOST_PLAYERS: usize = 16;
pub const MOST_CHANNELS: usize = 64;
/// The longest block that one pass writes, in frames: 100 milliseconds.
pub const MOST_BLOCK: usize = BUS_RATE as usize / 10;
/// The shortest loop, in samples: 10 milliseconds. Why: each turn of a loop is a read of the file.
pub const LEAST_LOOP: u64 = BUS_RATE as u64 / 100;

#[cfg(test)]
mod tests;
