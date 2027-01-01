// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The line against a real exchange (XTM.WBSps.ca#266). Run with test-exchange/run.sh; without the exchange these
//! tests are ignored.

use std::sync::{Arc, Mutex};
use std::time::Duration;
use wbs_telephone::companding::Law;
use wbs_telephone::{Account, Audio, Codec, Command, Event, Line, Security};

const AMPLITUDE: f64 = 8000.0;

/// What a line heard: the sample rate and the samples of its last call.
type Heard = Arc<Mutex<(u32, Vec<i16>)>>;

struct Tone {
    hertz: f64,
    sample_rate: f64,
    position: u64,
    heard: Heard,
}

impl Audio for Tone {
    fn send(&mut self, frame: &mut [i16]) {
        for sample in frame.iter_mut() {
            *sample = (AMPLITUDE * (std::f64::consts::TAU * self.hertz * self.position as f64 / self.sample_rate).sin()) as i16;
            self.position += 1;
        }
    }

    fn receive(&mut self, frame: &[i16]) {
        self.heard.lock().unwrap().1.extend_from_slice(frame);
    }
}

/// The level of one frequency over the last second heard.
fn level(heard: &Heard, hertz: f64) -> f64 {
    let heard = heard.lock().unwrap();
    let (rate, samples) = (heard.0 as usize, &heard.1);
    let last = &samples[samples.len().saturating_sub(rate)..];
    let (mut cosine, mut sine) = (0.0, 0.0);
    for (position, sample) in last.iter().enumerate() {
        let angle = std::f64::consts::TAU * hertz * position as f64 / rate as f64;
        cosine += f64::from(*sample) * angle.cos();
        sine += f64::from(*sample) * angle.sin();
    }
    (cosine * cosine + sine * sine).sqrt() * 2.0 / last.len().max(1) as f64
}

fn account(user: &str) -> Account {
    Account {
        exchange: std::env::var("WBS_TEST_EXCHANGE").expect("run test-exchange/run.sh").parse().unwrap(),
        user: user.into(),
        password: format!("test-{user}"),
        registration_seconds: 20,
        answer_by_itself: false,
        longest_call: Duration::from_secs(600),
        security: None,
    }
}

async fn line(account: Account, hertz: f64) -> (Line, Heard) {
    let heard = Heard::default();
    let kept = heard.clone();
    let audio = Box::new(move |rate| -> Box<dyn Audio> {
        *kept.lock().unwrap() = (rate, Vec::new());
        Box::new(Tone { hertz, sample_rate: f64::from(rate), position: 0, heard: kept.clone() })
    });
    (Line::start(account, audio).await.unwrap(), heard)
}

/// Waits for the event that `wanted` accepts; other events pass.
async fn wait_for(line: &mut Line, wanted: impl Fn(&Event) -> bool) -> Event {
    tokio::time::timeout(Duration::from_secs(60), async {
        loop {
            let event = line.events.recv().await.expect("the line stopped");
            println!("{event:?}");
            if wanted(&event) {
                return event;
            }
        }
    })
    .await
    .expect("the event did not come")
}

async fn registered(user: &str, hertz: f64) -> (Line, Heard) {
    let (mut line, heard) = line(account(user), hertz).await;
    wait_for(&mut line, |event| *event == Event::Registered).await;
    (line, heard)
}

fn ringing(event: &Event) -> bool {
    matches!(event, Event::Ringing { .. })
}

fn connected(event: &Event) -> bool {
    matches!(event, Event::Connected { .. })
}

fn ended(event: &Event) -> bool {
    matches!(event, Event::Ended(_))
}

async fn call(caller: &mut Line, number: &str, called: &mut Line) {
    caller.commands.send(Command::Dial(number.into())).unwrap();
    wait_for(called, ringing).await;
    called.commands.send(Command::Answer).unwrap();
    wait_for(called, connected).await;
    wait_for(caller, connected).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs the test exchange"]
async fn calls_go_both_ways_and_either_side_hangs_up() {
    let (mut first, first_heard) = registered("101", 700.0).await;
    let (mut second, second_heard) = registered("102", 1900.0).await;
    for (from_first, first_hangs_up) in [(true, true), (false, false), (true, false)] {
        if from_first {
            call(&mut first, "102", &mut second).await;
        } else {
            call(&mut second, "101", &mut first).await;
        }
        tokio::time::sleep(Duration::from_secs(3)).await;
        // each hears the other, and not itself
        for (heard, far, own) in [(&first_heard, 1900.0, 700.0), (&second_heard, 700.0, 1900.0)] {
            let (far, own) = (level(heard, far), level(heard, own));
            println!("far tone {far:.0}, own tone {own:.0}");
            assert!(far > 0.8 * AMPLITUDE && far < 1.2 * AMPLITUDE, "far tone {far}");
            assert!(own < 0.02 * AMPLITUDE, "own tone {own}");
        }
        let (hanging, other) = if first_hangs_up { (&mut first, &mut second) } else { (&mut second, &mut first) };
        hanging.commands.send(Command::HangUp).unwrap();
        wait_for(hanging, ended).await;
        wait_for(other, ended).await;
    }
}

/// Waits for the call and gives the codec it connected with.
async fn codec_of(line: &mut Line) -> Codec {
    match wait_for(line, connected).await {
        Event::Connected { codec } => codec,
        other => panic!("{other:?}"),
    }
}

/// Lines 101 and 102 of the test exchange have G.722; line 103 has G.711 only, so the exchange turns one into the
/// other between them.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs the test exchange"]
async fn wideband_lines_get_the_wideband_codec_and_a_narrow_one_does_not() {
    // 5000 and 6000 hertz are above the telephone band: heard only if G.722 is on both legs
    let (mut first, first_heard) = registered("101", 5000.0).await;
    let (mut second, second_heard) = registered("102", 6000.0).await;
    first.commands.send(Command::Dial("102".into())).unwrap();
    wait_for(&mut second, ringing).await;
    second.commands.send(Command::Answer).unwrap();
    assert_eq!((codec_of(&mut second).await, codec_of(&mut first).await), (Codec::G722, Codec::G722));
    tokio::time::sleep(Duration::from_secs(3)).await;
    let (at_second, at_first) = (level(&second_heard, 5000.0), level(&first_heard, 6000.0));
    println!("wideband tones heard: {at_second:.0} and {at_first:.0}");
    assert!(at_second > 0.7 * AMPLITUDE && at_first > 0.7 * AMPLITUDE);
    first.commands.send(Command::HangUp).unwrap();
    wait_for(&mut first, ended).await;
    wait_for(&mut second, ended).await;

    // a tone inside the telephone band from the wideband line too, so that the narrow one can hear it
    drop(first);
    let (mut first, first_heard) = registered("101", 700.0).await;
    let (mut narrow, narrow_heard) = registered("103", 1900.0).await;
    first.commands.send(Command::Dial("103".into())).unwrap();
    wait_for(&mut narrow, ringing).await;
    narrow.commands.send(Command::Answer).unwrap();
    let (narrow_codec, wide_codec) = (codec_of(&mut narrow).await, codec_of(&mut first).await);
    assert!(matches!(narrow_codec, Codec::G711(Law::ALaw | Law::MuLaw)), "{narrow_codec:?}");
    assert_eq!(wide_codec, Codec::G722, "the caller's leg stays wideband");
    println!("to the narrow line: {wide_codec:?} on the caller's leg, {narrow_codec:?} on the other");
    tokio::time::sleep(Duration::from_secs(3)).await;
    let (at_narrow, at_first) = (level(&narrow_heard, 700.0), level(&first_heard, 1900.0));
    println!("tones through the exchange's conversion: {at_narrow:.0} and {at_first:.0}");
    assert!(at_narrow > 0.7 * AMPLITUDE && at_first > 0.7 * AMPLITUDE);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs the test exchange"]
async fn busy_decline_cancel_and_the_time_limit() {
    let (mut first, _) = registered("101", 700.0).await;
    let mut limited = account("102");
    limited.longest_call = Duration::from_secs(3);
    let (mut second, _) = line(limited, 1900.0).await;
    wait_for(&mut second, |event| *event == Event::Registered).await;
    let (mut third, _) = registered("103", 440.0).await;

    // the time limit ends the call for both
    call(&mut first, "102", &mut second).await;
    // a third caller waits while the line is in a call, and rings on it when that call is over
    third.commands.send(Command::Dial("102".into())).unwrap();
    wait_for(&mut second, |event| matches!(event, Event::Waiting { callers } if callers.len() == 1)).await;
    assert_eq!(wait_for(&mut second, ended).await, Event::Ended("the longest call time is over".into()));
    wait_for(&mut first, ended).await;
    wait_for(&mut second, ringing).await;
    second.commands.send(Command::Answer).unwrap();
    wait_for(&mut second, connected).await;
    wait_for(&mut third, connected).await;
    third.commands.send(Command::HangUp).unwrap();
    wait_for(&mut third, ended).await;
    wait_for(&mut second, ended).await;

    // the called line declines
    first.commands.send(Command::Dial("102".into())).unwrap();
    wait_for(&mut second, ringing).await;
    second.commands.send(Command::HangUp).unwrap();
    wait_for(&mut second, ended).await;
    wait_for(&mut first, ended).await;

    // the caller gives up while it rings
    first.commands.send(Command::Dial("102".into())).unwrap();
    wait_for(&mut second, ringing).await;
    first.commands.send(Command::HangUp).unwrap();
    wait_for(&mut first, ended).await;
    wait_for(&mut second, ended).await;

    // and the lines still work
    call(&mut first, "102", &mut second).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs the test exchange"]
async fn a_wrong_password_does_not_register() {
    let mut wrong = account("103");
    wrong.password = "wrong".into();
    let (mut third, _) = line(wrong, 440.0).await;
    let event = wait_for(&mut third, |_| true).await;
    assert!(matches!(event, Event::RegistrationFailed(_)), "{event:?}");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs the test exchange"]
async fn a_restarted_exchange_is_registered_to_again() {
    let container = std::env::var("WBS_TEST_EXCHANGE_CONTAINER").expect("run test-exchange/run.sh");
    let (mut first, _) = registered("101", 700.0).await;
    let (mut second, _) = registered("102", 1900.0).await;
    let stopped = std::process::Command::new("docker").args(["exec", &container, "asterisk", "-rx", "core stop now"]).status().unwrap();
    assert!(stopped.success());
    tokio::time::sleep(Duration::from_secs(8)).await;
    // the exchange has forgotten both: wait for each to register again (events of before the stop are skipped)
    for line in [&mut first, &mut second] {
        while line.events.try_recv().is_ok() {}
        wait_for(line, |event| *event == Event::Registered).await;
    }
    call(&mut first, "102", &mut second).await;
}

/// Lines 104 and 105 of the test exchange have Opus only.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs the test exchange"]
async fn opus_lines_hear_each_other() {
    let (mut first, first_heard) = registered("104", 700.0).await;
    let (mut second, second_heard) = registered("105", 1900.0).await;
    first.commands.send(Command::Dial("105".into())).unwrap();
    wait_for(&mut second, ringing).await;
    second.commands.send(Command::Answer).unwrap();
    let codecs = (codec_of(&mut second).await, codec_of(&mut first).await);
    assert!(matches!(codecs, (Codec::Opus(_), Codec::Opus(_))), "{codecs:?}");
    tokio::time::sleep(Duration::from_secs(3)).await;
    let (at_second, at_first) = (level(&second_heard, 700.0), level(&first_heard, 1900.0));
    println!("Opus tones heard: {at_second:.0} and {at_first:.0}");
    assert!(at_second > 0.7 * AMPLITUDE && at_first > 0.7 * AMPLITUDE);
    first.commands.send(Command::HangUp).unwrap();
    wait_for(&mut first, ended).await;
    wait_for(&mut second, ended).await;
}

/// The name in the certificate of the test exchange (test-exchange/Dockerfile).
const EXCHANGE_NAME: &str = "exchange.test";

/// The certificate authority of the test exchange, as run.sh read it out of the container.
fn authority() -> Vec<u8> {
    std::fs::read(std::env::var("WBS_TEST_EXCHANGE_AUTHORITY").expect("run test-exchange/run.sh")).unwrap()
}

/// The account of a secure line: the TLS (Transport Layer Security) port of the exchange, and its authority trusted.
fn secure_account(user: &str) -> Account {
    let mut account = account(user);
    account.exchange.set_port(5061);
    account.security = Some(Security { server_name: EXCHANGE_NAME.into(), authorities: authority() });
    account
}

async fn secure_registered(user: &str, hertz: f64) -> (Line, Heard) {
    let (mut line, heard) = line(secure_account(user), hertz).await;
    wait_for(&mut line, |event| *event == Event::Registered).await;
    (line, heard)
}

/// Lines 106 and 107 of the test exchange take encrypted audio only, and here they come over its encrypted port.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs the test exchange"]
async fn secure_lines_hear_each_other_and_register_again_after_a_restart() {
    let container = std::env::var("WBS_TEST_EXCHANGE_CONTAINER").expect("run test-exchange/run.sh");
    let (mut first, first_heard) = secure_registered("106", 700.0).await;
    let (mut second, second_heard) = secure_registered("107", 1900.0).await;
    for from_first in [true, false] {
        if from_first {
            call(&mut first, "107", &mut second).await;
        } else {
            call(&mut second, "106", &mut first).await;
        }
        tokio::time::sleep(Duration::from_secs(3)).await;
        for (heard, far, own) in [(&first_heard, 1900.0, 700.0), (&second_heard, 700.0, 1900.0)] {
            let (far, own) = (level(heard, far), level(heard, own));
            println!("encrypted: far tone {far:.0}, own tone {own:.0}");
            assert!(far > 0.8 * AMPLITUDE && far < 1.2 * AMPLITUDE, "far tone {far}");
            assert!(own < 0.02 * AMPLITUDE, "own tone {own}");
        }
        let (hanging, other) = if from_first { (&mut first, &mut second) } else { (&mut second, &mut first) };
        hanging.commands.send(Command::HangUp).unwrap();
        wait_for(hanging, ended).await;
        wait_for(other, ended).await;
    }
    // what the exchange saw: both lines over its encrypted port
    let contacts = std::process::Command::new("docker").args(["exec", &container, "asterisk", "-rx", "pjsip show contacts"]).output().unwrap();
    let contacts = String::from_utf8_lossy(&contacts.stdout).into_owned();
    assert!(contacts.to_lowercase().matches("transport=tls").count() >= 2, "{contacts}");

    // the exchange stops: the encrypted connection is gone, and each line makes a new one and registers again
    let stopped = std::process::Command::new("docker").args(["exec", &container, "asterisk", "-rx", "core stop now"]).status().unwrap();
    assert!(stopped.success());
    tokio::time::sleep(Duration::from_secs(8)).await;
    for line in [&mut first, &mut second] {
        while line.events.try_recv().is_ok() {}
        wait_for(line, |event| *event == Event::Registered).await;
    }
    call(&mut first, "107", &mut second).await;
}

/// The exchange gives line 108 plain audio only. A secure line there is refused its dial by the exchange, and refuses
/// the exchange's plain call itself: no call goes on plain.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs the test exchange"]
async fn a_secure_line_makes_and_takes_no_plain_call() {
    let (mut secure, _) = secure_registered("108", 700.0).await;
    let (mut plain, _) = registered("102", 1900.0).await;
    secure.commands.send(Command::Dial("102".into())).unwrap();
    let event = wait_for(&mut secure, |event| !matches!(event, Event::Registered)).await;
    assert!(matches!(event, Event::Ended(_)), "the exchange refuses the encrypted offer: {event:?}");
    assert!(plain.events.try_recv().is_err(), "nothing rang");

    plain.commands.send(Command::Dial("108".into())).unwrap();
    let event = wait_for(&mut plain, ended).await;
    println!("the plain caller is told: {event:?}");
    while let Ok(event) = secure.events.try_recv() {
        assert!(!matches!(event, Event::Ringing { .. } | Event::Connected { .. }), "{event:?}");
    }
}

/// The certificate is checked: an exchange whose authority is not trusted, or whose certificate is for another name,
/// gets no connection: no registration is sent, and so no password.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs the test exchange"]
async fn an_exchange_whose_certificate_does_not_pass_gets_no_registration() {
    let mut unknown = secure_account("106");
    unknown.security = Some(Security { server_name: EXCHANGE_NAME.into(), authorities: Vec::new() });
    let mut other_name = secure_account("106");
    other_name.security = Some(Security { server_name: "another.test".into(), authorities: authority() });
    for (account, why) in [(unknown, "UnknownIssuer"), (other_name, "not valid for name")] {
        let (mut line, _) = line(account, 440.0).await;
        let event = wait_for(&mut line, |_| true).await;
        println!("{event:?}");
        assert!(matches!(&event, Event::RegistrationFailed(reason) if reason.contains(why)), "{why}: {event:?}");
    }
}
