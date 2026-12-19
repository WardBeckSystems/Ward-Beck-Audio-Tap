// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The CCU engine: applies a POST to the state, keeps what is still to be sent to each camera, and gives the reply.
//!
//! Why a struct with no I/O: the API (lib.rs) holds one behind a lock and sends its plans from a worker thread; the
//! tests make their own and read the plans without a camera.

use crate::model::{clean_name, Ccu, CAMS, RCPS};
use crate::route::{self, Plan};
use crate::types::{CamState, CcuPost, CcuState, RcpState};
use std::collections::BTreeSet;

/// What is still to be sent to one camera. Why: a knob drag sends many POSTs; the worker sends the last values once.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pending {
    pub keys: BTreeSet<&'static str>,
    pub auto_wb: bool,
}

/// The CCU: its state, what each camera still needs, and the last send's error of each.
#[derive(Clone, Debug, Default)]
pub struct Engine {
    pub ccu: Ccu,
    pub pending: Vec<Pending>,
    pub faults: Vec<String>,
}

impl Engine {
    /// Makes the engine of a (loaded) state. Why: lib.rs loads ccu.json once.
    pub fn new(mut ccu: Ccu) -> Engine {
        ccu.mend();
        Engine { ccu, pending: vec![Pending::default(); CAMS], faults: vec![String::new(); CAMS] }
    }

    /// Applies a parsed POST. Gives Err for an action that cannot be done (a recall of an empty scene).
    /// Why: one place for every change, from the face, IS-12 and LOGIC alike.
    pub fn apply(&mut self, b: &CcuPost) -> Result<(), String> {
        if let (Some(r), Some(p)) = (&b.rcp, b.pick) {
            let i = RCPS.iter().position(|x| x.eq_ignore_ascii_case(r)).ok_or("rcp: A | B")?;
            self.ccu.rcp[i] = p;
        }
        let Some(n) = b.cam else { return Ok(()) };
        let i = n as usize - 1;
        if let Some(s) = b.scene {
            let s = s as usize - 1;
            if b.store == Some(true) {
                self.ccu.cams[i].scenes[s] = Some(self.ccu.cams[i].paint.clone());
            } else {
                let p = self.ccu.cams[i].scenes[s].clone().ok_or(format!("SCENE {} is empty", s + 1))?;
                self.ccu.cams[i].paint = p;
                self.pending[i].keys.extend(route::all_keys());
            }
        }
        if let Some(set) = &b.set {
            let (nums, sws) = set.pairs();
            for (k, v) in nums {
                self.ccu.cams[i].paint.set(k, v);
                self.pending[i].keys.insert(k);
            }
            for (k, v) in sws {
                self.ccu.cams[i].paint.set_switch(k, v);
                self.pending[i].keys.insert(k);
            }
        }
        if let Some(name) = &b.name {
            self.ccu.cams[i].name = clean_name(name);
        }
        if let Some(l) = &b.link {
            let link = &mut self.ccu.cams[i].link;
            if let Some(v) = &l.visca {
                link.visca = v.trim().to_string();
            }
            if let Some(v) = &l.cc {
                link.cc = v.trim().to_string();
            }
            if let Some(v) = l.cc_channel {
                link.cc_channel = v;
            }
            self.pending[i].keys.extend(route::all_keys());
            self.faults[i].clear();
        }
        if b.resend == Some(true) {
            self.pending[i].keys.extend(route::all_keys());
        }
        if b.auto_wb == Some(true) {
            if self.ccu.cams[i].link.visca.trim().is_empty() {
                return Err(format!("CAM {n}: AUTO WB needs the camera's VISCA"));
            }
            self.pending[i].auto_wb = true;
        }
        Ok(())
    }

    /// Takes what is to be sent: each camera's link and plan, its pending list emptied. Why: the worker sends them.
    pub fn take_plans(&mut self) -> Vec<(usize, crate::model::Link, Plan)> {
        let mut out = Vec::new();
        for i in 0..CAMS {
            let p = std::mem::take(&mut self.pending[i]);
            if p.keys.is_empty() && !p.auto_wb {
                continue;
            }
            let cam = &self.ccu.cams[i];
            let keys: Vec<&str> = p.keys.iter().copied().collect();
            let plan = route::plan(&cam.paint, &cam.link, &keys, p.auto_wb);
            if !plan.visca.is_empty() || plan.cc.is_some() {
                out.push((i, cam.link.clone(), plan));
            }
        }
        out
    }

    /// Gives the reply of GET /api/ccu. Why: the face and the parameters read it.
    pub fn reply(&self) -> CcuState {
        CcuState {
            rcps: RCPS.iter().zip(&self.ccu.rcp).map(|(id, c)| RcpState { id: id.to_string(), cam: *c }).collect(),
            cams: self
                .ccu
                .cams
                .iter()
                .enumerate()
                .map(|(i, c)| CamState {
                    n: i as u32 + 1,
                    name: c.name.clone(),
                    paint: c.paint.clone(),
                    link: c.link.clone(),
                    scenes: c.scenes.iter().map(Option::is_some).collect(),
                    via: route::all_keys().into_iter().map(|k| (k.to_string(), route::via(k, &c.link))).collect(),
                    fault: self.faults[i].clone(),
                })
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{parse, PaintSet};
    use serde_json::json;

    /// A set is clamped, held for a camera with no link, and sent once linked.
    #[test]
    fn set_then_link_sends_the_paint() {
        let mut e = Engine::new(Ccu::default());
        e.apply(&parse(&json!({"cam": 3, "set": {"m_gain": 500}})).unwrap()).unwrap();
        assert_eq!(e.ccu.cams[2].paint.m_gain, 100.0);
        assert!(e.take_plans().is_empty(), "no link: held");
        e.apply(&parse(&json!({"cam": 3, "link": {"cc": "http://127.0.0.1:1", "cc_channel": 3}})).unwrap()).unwrap();
        let plans = e.take_plans();
        assert_eq!(plans.len(), 1);
        assert_eq!(plans[0].2.cc.as_ref().unwrap()["gain"], json!(200.0));
        assert!(e.take_plans().is_empty(), "sent once");
    }

    /// SCENE store then recall gives the stored paint back; an empty scene is an error.
    #[test]
    fn scenes_store_and_recall() {
        let mut e = Engine::new(Ccu::default());
        let b = |v| parse(&v).unwrap();
        e.apply(&b(json!({"cam": 1, "set": {"iris": 20}}))).unwrap();
        e.apply(&b(json!({"cam": 1, "scene": 2, "store": true}))).unwrap();
        e.apply(&b(json!({"cam": 1, "set": {"iris": 90}}))).unwrap();
        e.apply(&b(json!({"cam": 1, "scene": 2}))).unwrap();
        assert_eq!(e.ccu.cams[0].paint.iris, 20.0);
        assert!(e.apply(&b(json!({"cam": 1, "scene": 3}))).is_err());
        assert_eq!(e.reply().cams[0].scenes, vec![false, true, false, false]);
    }

    /// RCP B picks camera 5; a name is cut to 8 capitals; AUTO WB needs VISCA.
    #[test]
    fn rcp_pick_name_and_auto_wb() {
        let mut e = Engine::new(Ccu::default());
        e.apply(&parse(&json!({"rcp": "b", "pick": 5})).unwrap()).unwrap();
        assert_eq!(e.reply().rcps[1].cam, 5);
        e.apply(&parse(&json!({"cam": 5, "name": "jib camera left"})).unwrap()).unwrap();
        assert_eq!(e.ccu.cams[4].name, "JIB CAME");
        assert!(e.apply(&parse(&json!({"cam": 5, "auto_wb": true})).unwrap()).is_err());
    }

    /// Bad bodies are refused whole.
    #[test]
    fn bad_bodies_are_refused() {
        for v in [json!({"cam": 9, "set": {}}), json!({"set": {"iris": 1}}), json!({"cam": 1, "set": {"irs": 1}}), json!({"rcp": "C", "pick": 1}), json!({"rcp": "A"}), json!({"cam": 1, "scene": 5})] {
            assert!(parse(&v).is_err(), "{v}");
        }
        assert_eq!(parse(&json!({"cam": 1, "set": {"bars": true}})).unwrap().set, Some(PaintSet { bars: Some(true), ..Default::default() }));
    }
}
