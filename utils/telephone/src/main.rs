// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The command line trial of one telephone line (XTM.WBSps.ca#266): it registers, dials or waits, sends a tone, and
//! says how loud the far tone arrives.
//!
//! Usage: WBS_SIP_PASSWORD=... wbs-telephone EXCHANGE:PORT USER [--dial NUMBER] [--answer] [--tone HERTZ]
//!        [--listen HERTZ] [--seconds SECONDS] [--secure] [--authorities FILE]
//! --secure: encrypted signalling and audio (the port is then the exchange's TLS (Transport Layer Security) port,
//! usually 5061); --authorities: a file of certificate authorities to trust besides the public ones.
//! The password comes from the environment only, so that it does not show in the process list.

use std::sync::{Arc, Mutex};
use std::time::Duration;
use wbs_telephone::audio::Audio;
use wbs_telephone::{Account, Command, Event, Line, Security};

/// Sends a sine and measures the level of one frequency in what comes back (the Goertzel method).
struct Tone {
    send_hertz: f64,
    listen_hertz: f64,
    sample_rate: f64,
    position: u64,
    loudest: Arc<Mutex<f64>>,
}

impl Audio for Tone {
    fn send(&mut self, frame: &mut [i16]) {
        for sample in frame.iter_mut() {
            *sample = (8000.0 * (std::f64::consts::TAU * self.send_hertz * self.position as f64 / self.sample_rate).sin()) as i16;
            self.position += 1;
        }
    }

    fn receive(&mut self, frame: &[i16]) {
        let factor = 2.0 * (std::f64::consts::TAU * self.listen_hertz / self.sample_rate).cos();
        let (mut first, mut second) = (0.0, 0.0);
        for sample in frame {
            (first, second) = (f64::from(*sample) + factor * first - second, first);
        }
        let amplitude = (first * first + second * second - factor * first * second).max(0.0).sqrt() * 2.0 / frame.len() as f64;
        let mut loudest = self.loudest.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        *loudest = loudest.max(amplitude);
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let value = |name: &str| arguments.iter().position(|argument| argument == name).and_then(|place| arguments.get(place + 1));
    let (Some(exchange), Some(user)) = (arguments.first(), arguments.get(1)) else {
        return Err("usage: wbs-telephone EXCHANGE:PORT USER [--dial NUMBER] [--answer] [--tone HERTZ] [--listen HERTZ] [--seconds SECONDS] [--secure] [--authorities FILE]".into());
    };
    let seconds: u64 = value("--seconds").map(|text| text.parse()).transpose()?.unwrap_or(30);
    let send_hertz: f64 = value("--tone").map(|text| text.parse()).transpose()?.unwrap_or(1000.0);
    let listen_hertz: f64 = value("--listen").map(|text| text.parse()).transpose()?.unwrap_or(1000.0);
    let security = match arguments.iter().any(|argument| argument == "--secure") {
        true => Some(Security {
            server_name: exchange.rsplit_once(':').map_or(exchange.as_str(), |(host, _)| host).trim_matches(['[', ']']).to_string(),
            authorities: value("--authorities").map(std::fs::read).transpose()?.unwrap_or_default(),
        }),
        false => None,
    };
    let account = Account {
        exchange: tokio::net::lookup_host(exchange.as_str()).await?.next().ok_or("the exchange has no address")?,
        user: user.clone(),
        password: std::env::var("WBS_SIP_PASSWORD")?,
        registration_seconds: 120,
        answer_by_itself: arguments.iter().any(|argument| argument == "--answer"),
        longest_call: Duration::from_secs(4 * 3600),
        security,
    };
    let loudest = Arc::new(Mutex::new(0.0));
    let heard = loudest.clone();
    let mut line = Line::start(
        account,
        Box::new(move |rate| Box::new(Tone { send_hertz, listen_hertz, sample_rate: f64::from(rate), position: 0, loudest: heard.clone() })),
    )
    .await?;
    let mut number = value("--dial").cloned();
    let end = tokio::time::sleep(Duration::from_secs(seconds));
    tokio::pin!(end);
    loop {
        tokio::select! {
            _ = &mut end => break,
            _ = tokio::signal::ctrl_c() => break,
            event = line.events.recv() => {
                let Some(event) = event else { break };
                println!("{event:?}");
                if event == Event::Registered {
                    if let Some(number) = number.take() {
                        line.commands.send(Command::Dial(number))?;
                    }
                }
            }
        }
    }
    line.commands.send(Command::HangUp)?;
    tokio::time::sleep(Duration::from_millis(500)).await;
    println!("loudest {listen_hertz} hertz heard: {:.0} of 8000 sent", *loudest.lock().unwrap_or_else(|poisoned| poisoned.into_inner()));
    Ok(())
}
