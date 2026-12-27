// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the receive buffer: order, two paths, FEC (Forward Error Correction) repairs, random input.

use super::*;

/// An RTP (Real-time Transport Protocol) datagram.
fn datagram(sequence_number: u16, payload: &[u8]) -> Vec<u8> {
    let mut bytes = vec![0x80, 33];
    bytes.extend(sequence_number.to_be_bytes());
    bytes.extend([0; 8]);
    bytes.extend(payload);
    bytes
}

/// The FEC datagram of ST 2022-1 over `count` payloads from `base`, `offset` apart.
fn protection(base: u16, offset: u8, count: u8, payloads: &[Vec<u8>]) -> Vec<u8> {
    let covered: Vec<&Vec<u8>> = (0..count as usize).map(|step| &payloads[step * offset as usize]).collect();
    let longest = covered.iter().map(|payload| payload.len()).max().unwrap_or(0);
    let (mut length, mut payload_type, mut data) = (0u16, 0u8, vec![0u8; longest]);
    for payload in covered {
        length ^= payload.len() as u16;
        payload_type ^= 33;
        for (byte, more) in data.iter_mut().zip(payload) {
            *byte ^= more;
        }
    }
    let mut body = base.to_be_bytes().to_vec();
    body.extend(length.to_be_bytes());
    body.extend([0x80 | payload_type, 0, 0, 0, 0, 0, 0, 0, 0, offset, count, 0]);
    body.extend(data);
    datagram(0, &body)
}

fn payload(number: usize) -> Vec<u8> {
    vec![number as u8 + 1; 20 + number % 3]
}

#[test]
fn late_and_doubled_datagrams_come_out_once_in_order_and_over_the_wrap() {
    let mut receiver = Receiver::new(0.1);
    for (step, number) in [65534u16, 0, 65535, 0, 1].into_iter().enumerate() {
        receiver.media(0, &datagram(number, &[number as u8]), step as f64 * 0.001);
    }
    assert!(receiver.take(0.05).is_empty(), "held for the latency");
    assert_eq!(receiver.take(1.0), [vec![254], vec![255], vec![0], vec![1]]);
    assert_eq!((receiver.counters().duplicates, receiver.counters().lost), (1, 0));
}

#[test]
fn either_path_alone_gives_the_whole_stream() {
    let mut receiver = Receiver::new(0.1);
    for number in 0..50u16 {
        let now = number as f64 * 0.001;
        // the first path loses every third, then stops; the second runs 20 milliseconds behind and loses others
        if number % 3 != 0 && number < 30 {
            receiver.media(0, &datagram(number, &[number as u8]), now);
        }
        if number % 7 != 1 || number < 30 {
            receiver.media(1, &datagram(number, &[number as u8]), now + 0.02);
        }
    }
    let out = receiver.take(9.0);
    let counters = receiver.counters();
    let expected: Vec<Vec<u8>> = (0..50).filter(|number| !(*number >= 30 && number % 7 == 1)).map(|number: u16| vec![number as u8]).collect();
    assert_eq!(out, expected);
    assert_eq!(counters.lost, 2, "36 and 43, which both paths lost: {counters:?}");
    assert!(counters.path_missing[0] > 20 && counters.path_missing[1] == 0);
}

#[test]
fn a_column_and_row_matrix_repairs_a_burst() {
    // 4 columns, 3 rows; a burst takes a whole row and one more
    let payloads: Vec<Vec<u8>> = (0..12).map(payload).collect();
    let mut receiver = Receiver::new(0.1);
    let lost = [4usize, 5, 6, 7, 9];
    for number in (0..12).filter(|number| !lost.contains(number)) {
        receiver.media(0, &datagram(100 + number as u16, &payloads[number]), 0.0);
    }
    for column in 0..4 {
        receiver.repair_datagram(&protection(100 + column as u16, 4, 3, &payloads[column..]), 0.01);
    }
    for row in 0..3 {
        receiver.repair_datagram(&protection(100 + 4 * row as u16, 1, 4, &payloads[4 * row..]), 0.01);
    }
    assert_eq!(receiver.take(1.0), payloads);
    assert_eq!((receiver.counters().recovered, receiver.counters().lost), (5, 0));
}

#[test]
fn what_nothing_can_repair_is_counted() {
    let mut receiver = Receiver::new(0.1);
    receiver.media(0, &datagram(1, &[1]), 0.0);
    receiver.media(0, &datagram(4, &[4]), 0.0);
    assert_eq!(receiver.take(1.0), [vec![1], vec![4]]);
    assert_eq!(receiver.counters().lost, 2);
    // a new sender is not a loss
    receiver.media(0, &datagram(40000, &[9]), 1.0);
    assert_eq!(receiver.take(2.0), [vec![9]]);
    assert_eq!(receiver.counters().lost, 2);
}

#[test]
fn bare_datagrams_fall_back_to_the_second_path() {
    let mut receiver = Receiver::new(0.1);
    receiver.bare(0, b"one", 0.0);
    receiver.bare(1, b"one", 0.001);
    receiver.bare(1, b"two", 0.5);
    assert_eq!(receiver.take(0.5), [b"one".to_vec(), b"two".to_vec()]);
}
