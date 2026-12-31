// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The discovery of the router: the thread that looks for the routed inputs, opens them and closes them, so that the
//! audio loop (worker.rs) opens and closes none (WardBeckSystems/WBSps.ca-Site-building-tools#64).
//!
//! Why a separate file: a look for a flow reads folders and files and allocates, which the audio thread must not do.
//!
//! The two threads meet in one mailbox (`Mail`). The audio loop only tries its lock and never waits for it. This thread
//! holds it for a moment at a time and never while it opens a flow.

use std::sync::{Arc, Mutex, OnceLock};
use std::thread::Thread;
use std::time::{Duration, Instant};
use wbs_mxl::{engine, MxlFlow};
use wbs_rackio::{lock, Reader, MAXIMUM_CHANNELS};

use crate::{DESTINATIONS, SAMPLE_RATE};

/// The time between two tries to open a routed flow, and between two questions if a stalled input was made again.
pub(crate) const TRY_AGAIN: Duration = Duration::from_secs(1);

/// One routed input, as the two threads know it.
#[derive(Default)]
pub(crate) struct Wanted {
    pub(crate) flow_id: String,
    /// The audio loop has a reader of it, or one waits for the loop in `Mail::opened`.
    pub(crate) held: bool,
    /// The head of the reader that the loop holds stands still.
    pub(crate) stalled: bool,
    /// The flow that the reader holds, for a flow of this process (None: another writer's ring, or not held).
    pub(crate) own: Option<Arc<MxlFlow>>,
    /// When it was last tried or asked about (None: try it now).
    pub(crate) tried: Option<Instant>,
    /// Why it could not be opened, as last told to the audio loop (empty: nothing told).
    pub(crate) told: String,
}

impl Wanted {
    /// Tells if this input is to be looked at again in time: it is not held, or it is a flow of this process whose head
    /// stands still.
    ///
    /// Why: a writer that starts again, also with a new width, makes a new flow under the same id. The router kept
    /// the old one and gave silence until the input was routed again (Ward-Beck-Audio-Tap#129). A flow of another
    /// writer needs no question: it gives no head once its shape changes.
    fn is_open_question(&self) -> bool {
        !self.held || (self.stalled && self.own.is_some())
    }
}

/// What the audio loop and the discovery thread pass to each other.
pub(crate) struct Mail {
    /// Each routed input one time. The audio loop makes the list again when the routes change.
    pub(crate) wanted: Vec<Wanted>,
    /// The readers that were opened, for the audio loop to take (None: let the reader of this input go).
    pub(crate) opened: Vec<(String, Option<Reader>)>,
    /// Why an input could not be opened, each time the reason changes.
    pub(crate) failed: Vec<(String, String)>,
    /// The readers that the audio loop let go. This thread closes them.
    pub(crate) retired: Vec<Reader>,
    /// The texts that the audio loop has no use for any more. This thread frees them.
    pub(crate) retired_texts: Vec<String>,
}

/// The mailbox of one worker, and the thread that serves it.
pub(crate) struct Discovery {
    pub(crate) mail: Mutex<Mail>,
    thread: OnceLock<Thread>,
}

/// One question of a look: the flow, and the flow object that a held input reads now (None: the input is not held).
type Question = (String, Option<Arc<MxlFlow>>);
/// The answer to one question: the opened input, or why it cannot be one.
type Answer = (Question, Result<Reader, String>);

/// Opens the routed flow `flow_id` as an input of the router, or gives why it cannot be one.
pub(crate) fn open_input(flow_id: &str) -> Result<Reader, String> {
    match Reader::open(flow_id) {
        Some(reader) if reader.rate() != SAMPLE_RATE => Err(format!("{flow_id}: {} Hz (the router runs at 48 kHz)", reader.rate())),
        Some(reader) if !(1..=MAXIMUM_CHANNELS).contains(&reader.channels()) => Err(format!("{flow_id}: {} channels", reader.channels())),
        Some(reader) => Ok(reader),
        None => Err(format!("{flow_id} not found")),
    }
}

impl Discovery {
    pub(crate) fn new() -> Discovery {
        let mail = Mail { wanted: Vec::new(), opened: Vec::new(), failed: Vec::new(), retired: Vec::with_capacity(DESTINATIONS), retired_texts: Vec::with_capacity(4 * DESTINATIONS) };
        Discovery { mail: Mutex::new(mail), thread: OnceLock::new() }
    }

    /// Wakes the discovery thread, when it runs. It does not wait and does not allocate.
    pub(crate) fn wake(&self) {
        if let Some(thread) = self.thread.get() {
            thread.unpark();
        }
    }

    /// Does one look: it closes the readers that were let go, tries each input that is due, and asks about each stalled
    /// input of this process if its writer made it again. Gives the time until the next one is due, or None when there is
    /// none. `closing` is an empty list that the caller keeps, so that the list of the audio loop keeps its room.
    pub(crate) fn look(&self, now: Instant, closing: &mut Vec<Reader>) -> Option<Duration> {
        let due = self.questions(now, closing);
        closing.clear();
        // No lock while a flow is looked for. `before` is the flow of a held input that the loop reads now.
        let answers = due
            .into_iter()
            .filter(|(flow_id, before)| before.as_ref().is_none_or(|held| engine().flow(flow_id).is_some_and(|current| !Arc::ptr_eq(held, &current))))
            .map(|question| {
                let answer = open_input(&question.0);
                (question, answer)
            })
            .collect();
        self.deliver(answers, now)
    }

    /// Takes the readers that were let go into `closing`, and gives each input that is due. Why: apart from `deliver`, so
    /// that a test changes the routes between the two, as the audio loop can.
    pub(crate) fn questions(&self, now: Instant, closing: &mut Vec<Reader>) -> Vec<Question> {
        let mut mail = lock(&self.mail);
        std::mem::swap(&mut mail.retired, closing);
        mail.retired_texts.clear();
        mail.wanted
            .iter_mut()
            .filter(|wanted| wanted.is_open_question() && wanted.tried.is_none_or(|tried| now.duration_since(tried) >= TRY_AGAIN))
            .map(|wanted| {
                wanted.tried = Some(now);
                (wanted.flow_id.clone(), wanted.own.clone().filter(|_| wanted.held))
            })
            .collect()
    }

    /// Puts the answers into the mailbox, and gives the time until the next input is due (see `look`).
    pub(crate) fn deliver(&self, answers: Vec<Answer>, now: Instant) -> Option<Duration> {
        let mut guard = lock(&self.mail);
        let Mail { wanted, opened, failed, .. } = &mut *guard;
        for ((flow_id, before), answer) in answers {
            // A route that was taken away, or an input that the loop let go in the meantime, gets no answer.
            let Some(entry) = wanted.iter_mut().find(|entry| entry.flow_id == flow_id) else { continue };
            let still_asked = match &before {
                Some(flow) => entry.held && entry.own.as_ref().is_some_and(|held| Arc::ptr_eq(held, flow)),
                None => !entry.held,
            };
            if !still_asked {
                continue;
            }
            match answer {
                Ok(reader) => {
                    entry.held = true;
                    entry.stalled = false;
                    entry.own = match &reader {
                        Reader::Own(flow) => Some(flow.clone()),
                        Reader::Ext(_) => None,
                    };
                    entry.told.clear();
                    opened.push((flow_id, Some(reader)));
                }
                Err(why) => {
                    if before.is_some() {
                        // Made again as a flow that the router cannot take: the old one is let go.
                        entry.held = false;
                        entry.own = None;
                        opened.push((flow_id.clone(), None));
                    }
                    if why != entry.told {
                        entry.told.clone_from(&why);
                        failed.push((flow_id, why));
                    }
                }
            }
        }
        wanted.iter().filter(|entry| entry.is_open_question()).map(|entry| entry.tried.map_or(Duration::ZERO, |tried| TRY_AGAIN.saturating_sub(now.duration_since(tried)))).min()
    }

    /// Looks each time an input is due, and each time the audio loop wakes it. It does not return.
    pub(crate) fn run(&self) {
        let _ = self.thread.set(std::thread::current());
        let mut closing = Vec::with_capacity(DESTINATIONS);
        loop {
            match self.look(Instant::now(), &mut closing) {
                Some(wait) => std::thread::park_timeout(wait),
                None => std::thread::park(),
            }
        }
    }
}
