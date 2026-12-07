// Copyright (c) 2016 Tony Kuzub. All rights reserved. Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). Distribution and reuse, in part or in any form, is strictly frowned upon; usage and permissions: 1@like.audio
//! How the 2048-port matrix is sliced into virtual productions (facilities): 32 slices of 64,
//! each 24 panels, 8 IFB/Mic, 16 remotes and 16 utility ports.

use serde_json::{json, Value};

pub struct Section {
    pub kind: &'static str,
    pub count: i64,
    pub label: &'static str,
}

#[derive(Clone, Debug)]
pub struct Port {
    pub gid: i64,
    pub facility: usize,
    pub local: i64,
    pub kind: &'static str,
    pub label: String,
}

pub struct Profile {
    pub name: &'static str,
    pub prefix: &'static str,
    pub ports: i64,
    pub slice: i64,
    pub facilities: usize,
    pub sections: Vec<Section>,
    pub mcom_size: i64,
    pub tcp_base: i64,
    pub port_list: Vec<Port>,
}

pub fn pad2(n: i64) -> String {
    format!("{n:02}")
}

pub fn pad3(n: i64) -> String {
    format!("{n:03}")
}

impl Default for Profile {
    fn default() -> Self {
        Self::new()
    }
}

impl Profile {
    /// The default profile ('WBS virtual MicroCOM II').
    pub fn new() -> Self {
        let sections = vec![
            Section { kind: "panel", count: 24, label: "PNL" },
            Section { kind: "ifb", count: 8, label: "IFB" },
            Section { kind: "remote", count: 16, label: "RMT" },
            Section { kind: "util", count: 16, label: "UTL" },
        ];
        let (ports, slice) = (2048i64, 64i64);
        let mut p = Profile {
            name: "WBS virtual MicroCOM II",
            prefix: "PROD",
            ports,
            slice,
            facilities: (ports / slice) as usize,
            sections,
            mcom_size: 96,
            tcp_base: 7000,
            port_list: Vec::new(),
        };
        let used: i64 = p.sections.iter().map(|s| s.count).sum();
        let mut kinds: Vec<(&'static str, String)> = Vec::new();
        for s in &p.sections {
            for i in 0..s.count {
                kinds.push((s.kind, format!("{}{}", s.label, pad2(i + 1))));
            }
        }
        for i in 0..(slice - used) {
            kinds.push(("spare", format!("SPR{}", pad2(i + 1))));
        }
        for f in 0..p.facilities {
            for (i, (kind, lbl)) in kinds.iter().enumerate() {
                let local = i as i64 + 1;
                let label = format!("{} {}", p.fname(f as i64), lbl);
                p.port_list.push(Port { gid: f as i64 * slice + local, facility: f, local, kind, label });
            }
        }
        p
    }

    pub fn fname(&self, f: i64) -> String {
        format!("{}{}", self.prefix, pad2(f + 1))
    }

    pub fn port(&self, gid: i64) -> Result<&Port, String> {
        if !(1..=self.ports).contains(&gid) {
            return Err(format!("port {gid} out of range 1..{}", self.ports));
        }
        Ok(&self.port_list[(gid - 1) as usize])
    }

    /// Global port for a MicroCOM bus number in a facility (None if outside the slice).
    pub fn gid(&self, facility: i64, local: i64) -> Option<i64> {
        if (1..=self.slice).contains(&local) && facility >= 0 && facility < self.facilities as i64 {
            Some(facility * self.slice + local)
        } else {
            None
        }
    }

    pub fn describe(&self) -> Value {
        let sections: Vec<Value> =
            self.sections.iter().map(|s| json!({"kind": s.kind, "count": s.count, "label": s.label})).collect();
        json!({"name": self.name, "facilityPrefix": self.prefix, "ports": self.ports, "slice": self.slice,
            "facilities": self.facilities, "sections": sections, "mcomSize": self.mcom_size, "tcpBase": self.tcp_base})
    }
}
