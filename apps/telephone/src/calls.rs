// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The calls: a thread with its own asynchronous runtime, one task a line, that runs the SIP (Session Initiation
//! Protocol) line of `utils/telephone` and tells the state what happens.
//!
//! Why a separate file: the Tap is made of plain threads; only the telephone needs the runtime. A line registers,
//! and registers again after any failure, whether or not a page is open.

use crate::{lock, Call, Registration, LINES};
use std::sync::OnceLock;
use std::time::Duration;
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use wbs_telephone::companding::Law;
use wbs_telephone::{Account, Audio, Codec, Command, Event, Line, Security};

/// What a line's task is told.
pub enum Order {
    /// The account changed: start the line again (None: stop it).
    Configure,
    Call(Command),
}

/// The senders to the line tasks, filled when the thread starts.
static ORDERS: OnceLock<Vec<UnboundedSender<Order>>> = OnceLock::new();

/// Sends an order to line `index`. Nothing happens before `start`.
pub fn order(index: usize, order: Order) {
    if let Some(sender) = ORDERS.get().and_then(|senders| senders.get(index)) {
        let _ = sender.send(order);
    }
}

/// The audio of one call: the packet side of the line's two queues (worker.rs has the flow side).
struct Bridge {
    index: usize,
}

impl Audio for Bridge {
    fn send(&mut self, frame: &mut [i16]) {
        let mut samples = vec![0.0; frame.len()];
        let mut queues = crate::worker::queues(self.index);
        queues.to_caller.pop(&mut samples);
        let call_rate = queues.call_rate;
        queues.keypad.sound(&mut samples, call_rate);
        for (out, sample) in frame.iter_mut().zip(samples) {
            *out = (sample.clamp(-1.0, 1.0) * 32767.0) as i16;
        }
    }

    fn receive(&mut self, frame: &[i16]) {
        crate::worker::queues(self.index).from_caller.push(frame.iter().map(|&sample| f32::from(sample) / 32768.0));
    }
}

/// The number or name in a From header: `"Ann" <sip:102@host>;tag=1` gives `102`.
pub fn caller_name(from: &str) -> String {
    let address = from.split_once("sip:").map_or(from, |(_, rest)| rest);
    address.split(['@', '>', ';']).next().unwrap_or("").chars().take(40).collect()
}

/// Puts an event of line `index` into the state.
pub fn note(state: &mut crate::State, index: usize, event: Event) {
    let line = &mut state.lines[index];
    match event {
        Event::Registered => {
            line.registration = Registration::Registered;
            line.error.clear();
        }
        Event::RegistrationFailed(reason) => {
            line.registration = Registration::Failed;
            line.error = format!("registration: {reason}");
        }
        Event::Ringing { caller } => {
            line.call = Call::Ringing;
            line.caller = caller_name(&caller);
        }
        Event::Waiting { callers } => line.waiting = callers.iter().map(|from| caller_name(from)).collect(),
        Event::Connected { codec } => {
            // Answered, but held off air until the operator puts the caller on. A call that only changes its codec stays
            // as the operator has it.
            if line.call != Call::Connected {
                line.on_air = false;
                line.held = false;
            }
            line.call = Call::Connected;
            line.codec = Some(match codec {
                Codec::Opus(_) => "Opus",
                Codec::G722 => "G.722",
                Codec::G711(Law::ALaw) => "G.711 A-law",
                Codec::G711(Law::MuLaw) => "G.711 mu-law",
            });
        }
        Event::Ended(reason) => {
            // "the line is in use" refuses a dial and leaves the call that is there
            if reason != "the line is in use" {
                line.call = Call::Idle;
                line.codec = None;
                line.caller.clear();
                line.on_air = false;
                line.held = false;
            }
            line.last_end = reason;
        }
    }
}

/// The file of certificate authorities that the secure lines trust besides the public ones: beside the Tap log, PEM
/// (Privacy-Enhanced Mail) text, put there by the owner of the Tap. Why a file and no request: what a line trusts is
/// then changed only by someone who can write the Tap's own folder.
pub fn trusted_certificates_path() -> std::path::PathBuf {
    wbs_log::log_path().with_file_name("telephone-trusted-certificates.pem")
}

/// The exchange as the operator gave it, with its port (5061 for a secure line, else 5060, when none is given), and
/// the name alone: what the certificate of a secure line's exchange must be for.
pub fn exchange_address(exchange: &str, secure: bool) -> (String, String) {
    match exchange.rsplit_once(':') {
        Some((name, _)) => (exchange.to_string(), name.to_string()),
        None => (format!("{exchange}:{}", if secure { 5061 } else { 5060 }), exchange.to_string()),
    }
}

/// Starts the line's SIP side, resolving the exchange's name.
async fn connect(index: usize) -> Result<Option<Line>, String> {
    let (settings, password) = {
        let state = lock();
        let line = &state.lines[index];
        (line.settings.clone(), line.password.clone())
    };
    if settings.exchange.is_empty() || settings.user.is_empty() {
        return Ok(None);
    }
    let (with_port, server_name) = exchange_address(&settings.exchange, settings.secure);
    // a file that is not there: the public certificate authorities only
    let security = settings.secure.then(|| Security { server_name, authorities: std::fs::read(trusted_certificates_path()).unwrap_or_default() });
    let exchange = tokio::net::lookup_host(with_port.as_str()).await.map_err(|error| format!("{with_port}: {error}"))?.next().ok_or(format!("{with_port} has no address"))?;
    let account = Account {
        exchange,
        user: settings.user,
        password,
        registration_seconds: 120,
        answer_by_itself: settings.answer_by_itself,
        longest_call: Duration::from_secs(settings.longest_call_seconds),
        security,
    };
    let audio = move |rate: u32| -> Box<dyn Audio> {
        crate::worker::queues(index).set_rate(rate as usize);
        Box::new(Bridge { index })
    };
    Line::start(account, Box::new(audio)).await.map(Some).map_err(|error| error.to_string())
}

/// The task of one line.
async fn run_line(index: usize, mut orders: UnboundedReceiver<Order>) {
    let mut line: Option<Line> = None;
    let mut wanted = true;
    loop {
        if wanted {
            wanted = false;
            line = None;
            {
                let mut state = lock();
                let status = &mut state.lines[index];
                status.registration = if status.settings.exchange.is_empty() { Registration::Off } else { Registration::Registering };
                status.call = Call::Idle;
                status.codec = None;
                status.caller.clear();
                status.waiting.clear();
                status.error.clear();
            }
            match connect(index).await {
                Ok(started) => line = started,
                Err(error) => {
                    let mut state = lock();
                    state.lines[index].registration = Registration::Failed;
                    state.lines[index].error = error;
                }
            }
        }
        // a line that could not start is tried again
        let retry = line.is_none() && lock().lines[index].registration == Registration::Failed;
        tokio::select! {
            order = orders.recv() => match order {
                Some(Order::Configure) => wanted = true,
                Some(Order::Call(command)) => {
                    if let Some(line) = &line {
                        let _ = line.commands.send(command);
                    }
                }
                None => return,
            },
            event = async { match &mut line { Some(line) => line.events.recv().await, None => std::future::pending().await } } => {
                match event {
                    Some(event) => {
                        let ended = matches!(event, Event::Ended(_));
                        let mut state = lock();
                        note(&mut state, index, event);
                        crate::worker::publish(&state);
                        drop(state);
                        if ended {
                            crate::worker::queues(index).clear();
                        }
                    }
                    None => line = None,
                }
            }
            _ = tokio::time::sleep(Duration::from_secs(10)), if retry => wanted = true,
        }
    }
}

/// Starts the thread of the lines. Why: the plugin's start calls it once.
pub fn start() {
    let (senders, receivers): (Vec<_>, Vec<_>) = (0..LINES).map(|_| unbounded_channel()).unzip();
    if ORDERS.set(senders).is_err() {
        return;
    }
    wbs_plugin::spawn_named("telephone-calls", move || {
        let runtime = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
            Ok(runtime) => runtime,
            Err(error) => return wbs_log::warn("telephone", &format!("no runtime: {error}")),
        };
        tokio::task::LocalSet::new().block_on(&runtime, async {
            for (index, orders) in receivers.into_iter().enumerate() {
                tokio::task::spawn_local(run_line(index, orders));
            }
            while !wbs_common::is_shutting_down() {
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        });
    });
}
