// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The orders from the control to the audio thread, and the streams that come back.
//!
//! The audio thread only tries the lock. A stream that it is done with goes back in the mail, so that the control gives
//! its memory back and the audio thread never does.

use crate::stream::Stream;
use std::sync::{Arc, Mutex, MutexGuard, TryLockError};

/// Locks `mutex`, also when a thread that held it ended badly. Not for the audio thread.
pub(crate) fn lock<Content>(mutex: &Mutex<Content>) -> MutexGuard<'_, Content> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub(crate) enum Order {
    /// Goes on with this stream at sample `at` of the media clock.
    ///
    /// `follows_clock`: when the order comes late, the first frames are left out, because their time is over. Without it
    /// the start moves to the present, and nothing is left out. All the orders of one mail move by the same number.
    Start { stream: Arc<Stream>, at: u64, follows_clock: bool },
    Stop,
}

/// The mail of one player.
#[derive(Default)]
pub(crate) struct Letters {
    pub order: Option<Order>,
    /// The streams that the audio thread is done with.
    pub returned: [Option<Arc<Stream>>; 2],
}

#[derive(Default)]
pub(crate) struct Mail(Mutex<Vec<Letters>>);

impl Mail {
    pub fn new(player_count: usize) -> Mail {
        Mail(Mutex::new((0..player_count).map(|_| Letters::default()).collect()))
    }

    /// Control: puts `orders` in, all at one time, so that the audio thread finds all or none. An order that was not
    /// taken yet is replaced.
    pub fn put(&self, orders: Vec<(usize, Order)>) {
        let mut done_with = Vec::with_capacity(orders.len());
        let mut letters = lock(&self.0);
        for (player, order) in orders {
            let place = &mut letters[player];
            done_with.push((place.order.replace(order), std::mem::take(&mut place.returned)));
        }
        drop(letters);
        // The memory goes back here, after the lock was let go.
        drop(done_with);
    }

    /// Control: gives back the memory of the streams that the audio thread is done with.
    pub fn empty(&self) {
        let done_with: Vec<_> = lock(&self.0).iter_mut().map(|letters| std::mem::take(&mut letters.returned)).collect();
        drop(done_with);
    }

    /// Audio thread: gives the letters, when nobody else has them.
    pub fn try_open(&self) -> Option<MutexGuard<'_, Vec<Letters>>> {
        match self.0.try_lock() {
            Ok(letters) => Some(letters),
            Err(TryLockError::Poisoned(poisoned)) => Some(poisoned.into_inner()),
            Err(TryLockError::WouldBlock) => None,
        }
    }
}
