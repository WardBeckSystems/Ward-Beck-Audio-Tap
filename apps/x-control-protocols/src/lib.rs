// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The check that every MXL (Media eXchange Layer) VIDEO plugin publishes all its controls on every control
//! protocol of the Tap.
//!
//! Why: the user (2026-12-19) asked that every MXL VIDEO plugin publish, by default, all its controls on SMPTE
//! (Society of Motion Picture and Television Engineers) ST 2138 and on every other control protocol of the Tap.
//! There is no flag to turn on: each plugin declares its parameters in the one parameter registry of the plugin
//! crate at plug time, and each protocol reads that registry. So a plugin is published when (1) each parameter's
//! module is the plugin's own name (the protocols give each plugin a device and fill it with the parameters of that
//! name), (2) the parameter has a read (a value) and, for a control, a write, and (3) its path is one that every
//! protocol can carry (one RPC (Remote Procedure Call) name, one OSC (Open Sound Control) address, one Ember+
//! element).
//!
//! The crate has no code of its own: its test (tests/every_protocol.rs) plugs every apps/x-* plugin and every
//! protocol into one process, as the host does, and reads each protocol's own tree: NMOS (Networked Media Open
//! Specifications) IS-12 (the device model), NMOS IS-07 (the tallies, the lamps), Ember+ (the Glow tree), SMPTE
//! ST 2138 (the device model), RPC (the method list), OSC (the address space) and SNMP (Simple Network Management
//! Protocol: the transmitted MIB (Management Information Base)). It also writes and checks the "Control by a
//! protocol" block of each crate's README. A new apps/x-* crate goes into the test's list of plugs.
