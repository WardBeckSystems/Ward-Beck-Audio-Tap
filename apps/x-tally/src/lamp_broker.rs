// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The MQTT (Message Queuing Telemetry Transport) connection of the TALLY LAMPS: the will, the retained states and the
//! health reports.
//!
//! Why a separate file: lamps.rs was longer than a file may be (host/tests/file-length.py). It is a part of lamps.rs
//! (`mod lamp_broker` there), so that it reads the lamp table under the same lock.

use super::{lock, state_message, take_health, Broker, Lamps};
use crate::mqtt;
use serde_json::Value;
use std::collections::HashMap;
use std::io::{Read as _, Write as _};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

/// One connection to the broker: the will, the retained states, the health reports. Returns when the settings change or
/// the connection ends.
pub(super) fn session(broker: &Broker, generation: u64) -> Result<(), String> {
    let address = (broker.host.as_str(), broker.port).to_socket_addrs().map_err(|error| error.to_string())?.next().ok_or("no address")?;
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(3)).map_err(|error| error.to_string())?;
    let _ = stream.set_read_timeout(Some(Duration::from_millis(50)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));
    let alive_topic = format!("{}/tap", broker.prefix);
    let client = format!("wbs-tally-{}", std::process::id());
    let fields = mqtt::Connect { client: &client, will_topic: &alive_topic, will: "offline", username: &broker.username, password: &broker.password, keep_alive_seconds: 30 };
    stream.write_all(&mqtt::connect(&fields)).map_err(|error| error.to_string())?;
    let (mut received, mut buffer) = (Vec::new(), [0u8; 2048]);
    let mut published: HashMap<usize, String> = HashMap::new();
    let (mut accepted, start, mut pinged, mut heard) = (false, Instant::now(), Instant::now(), Instant::now());
    loop {
        match stream.read(&mut buffer) {
            Ok(0) => return Err("the broker closed the connection".into()),
            Ok(length) => {
                received.extend_from_slice(&buffer[..length]);
                heard = Instant::now();
            }
            Err(error) if matches!(error.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
            Err(error) => return Err(error.to_string()),
        }
        while let Some((first, body)) = mqtt::take(&mut received)? {
            if first == 0x20 {
                if body.get(1) != Some(&0) {
                    return Err(format!("the broker refused the connection (code {})", body.get(1).copied().unwrap_or(255)));
                }
                accepted = true;
                stream.write_all(&mqtt::publish(&alive_topic, "online")).map_err(|error| error.to_string())?;
                stream.write_all(&mqtt::subscribe(&format!("{}/+/health", broker.prefix))).map_err(|error| error.to_string())?;
                let mut lamps = lock();
                lamps.connected = true;
                lamps.mqtt_error.clear();
            } else if first & 0xF0 == 0x30 {
                // a retained report is old news: it must not make a silent lamp look heard
                if first & 0x01 == 0 {
                    health_message(&mut lock(), &broker.prefix, &body, Instant::now());
                }
            }
        }
        if !accepted {
            if start.elapsed() > Duration::from_secs(5) {
                return Err("no answer to CONNECT".into());
            }
            continue;
        }
        let messages: Vec<(usize, String)> = {
            let lamps = lock();
            if lamps.broker_generation != generation {
                drop(lamps);
                let _ = stream.write_all(&mqtt::publish(&alive_topic, "offline"));
                let _ = stream.write_all(&[0xE0, 0]);
                return Ok(());
            }
            let now = Instant::now();
            // a lamp that was taken away: its retained state goes
            let gone = published.keys().filter(|number| !lamps.devices.contains_key(number)).map(|number| (*number, String::new()));
            gone.chain(lamps.devices.keys().filter_map(|number| state_message(&lamps, *number, now).map(|message| (*number, message))))
                .filter(|(number, message)| published.get(number) != Some(message))
                .collect()
        };
        for (number, message) in messages {
            stream.write_all(&mqtt::publish(&format!("{}/{number}/state", broker.prefix), &message)).map_err(|error| error.to_string())?;
            if message.is_empty() {
                published.remove(&number);
            } else {
                published.insert(number, message);
            }
        }
        if pinged.elapsed() > Duration::from_secs(10) {
            stream.write_all(&mqtt::PING).map_err(|error| error.to_string())?;
            pinged = Instant::now();
        }
        if heard.elapsed() > Duration::from_secs(45) {
            return Err("the broker went silent".into());
        }
    }
}

/// Takes a message of `<prefix>/<lamp>/health`.
fn health_message(lamps: &mut Lamps, prefix: &str, body: &[u8], now: Instant) {
    let Some((topic, payload)) = mqtt::published(body) else { return };
    let number = topic.strip_prefix(prefix).and_then(|rest| rest.strip_prefix('/')).and_then(|rest| rest.strip_suffix("/health")).and_then(|number| number.parse::<usize>().ok());
    if let (Some(number), Ok(Value::Object(report))) = (number, serde_json::from_slice::<Value>(payload)) {
        let _ = take_health(lamps, number, &report, now);
    }
}

/// The MQTT thread: a session while MQTT is on, again 3 seconds after one ends.
pub(super) fn broker_loop() {
    loop {
        let (broker, generation) = {
            let lamps = lock();
            (lamps.broker.clone(), lamps.broker_generation)
        };
        if broker.on && !broker.host.is_empty() {
            let result = session(&broker, generation);
            let mut lamps = lock();
            lamps.connected = false;
            if let Err(error) = result {
                if lamps.mqtt_error != error {
                    wbs_log::warn("tally", &format!("lamps, MQTT {}:{}: {error}", broker.host, broker.port));
                }
                lamps.mqtt_error = error;
                drop(lamps);
                std::thread::sleep(Duration::from_secs(3));
            }
        } else {
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}
