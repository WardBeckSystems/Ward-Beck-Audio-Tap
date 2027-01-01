// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! One SIP (Session Initiation Protocol) telephone line (XTM.WBSps.ca#266): it registers to an exchange, makes and
//! takes one call at a time (callers wait behind it), and carries one mono channel each way: G.722 (wideband), else G.711.
//!
//! Limits, so that a line cannot be abused (XTM.WBSps.ca#266):
//! - SIP packets are taken from the exchange's address only.
//! - One call at a time, three callers waiting behind it: the next gets BUSY.
//! - A dialled number is digits, * # and a leading + only, at most 32 characters.
//! - A call ends by itself after the longest call time of the account.
//! - No call is answered unless the account says so, or the operator answers it.
//!
//! The password lives in memory only: this library writes no file.
//! Encryption is a choice of the account (`Account::security`), off unless asked for. Without it SIP goes over UDP
//! (User Datagram Protocol) and the audio as plain RTP (Real-time Transport Protocol): a trusted network only. With it
//! SIP goes over TLS (Transport Layer Security) with the exchange's certificate checked, the audio as SRTP (Secure
//! Real-time Transport Protocol, protection.rs), and a call that the far side would only carry plain is refused.

pub mod audio;
pub mod codec;
pub mod companding;
mod line;
pub mod packet;
pub mod protection;
pub mod session;
mod signalling;

pub use audio::Audio;
pub use codec::Codec;
pub use line::{Account, AudioSource, Command, Event, Line, Security, NO_ENCRYPTED_ANSWER, QUEUE};
