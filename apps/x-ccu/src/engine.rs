// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The CCU (Camera Control Unit) engine: applies a POST to the state, keeps what is still to be sent to each camera, and gives the reply.
//!
//! Why a struct with no I/O: the API (Application Programming Interface) (lib.rs) holds one behind a lock and sends its plans from a worker thread; the
//! tests make their own and read the plans without a camera.

use crate::model::{clean_name, Ccu, CAMS, RCPS};
use crate::route::{self, Plan};
use crate::types::{CamState, CcuPost, CcuState, RcpState};
use std::collections::BTreeSet;

/// What is still to be sent to one camera. Why: a knob drag sends many POSTs; the worker sends the last values once.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pending {
    pub keys: BTreeSet<&'static str>,
    pub auto_white_balance: bool,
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
    pub fn apply(&mut self, body: &CcuPost) -> Result<(), String> {
        if let (Some(panel), Some(pick)) = (&body.rcp, body.pick) {
            let index = RCPS.iter().position(|candidate| candidate.eq_ignore_ascii_case(panel)).ok_or("rcp: A | B")?;
            self.ccu.rcp[index] = pick;
        }
        let Some(number) = body.cam else { return Ok(()) };
        let index = number as usize - 1;
        if let Some(scene) = body.scene {
            let scene = scene as usize - 1;
            if body.store == Some(true) {
                self.ccu.cams[index].scenes[scene] = Some(self.ccu.cams[index].paint.clone());
            } else {
                let pick = self.ccu.cams[index].scenes[scene].clone().ok_or(format!("SCENE {} is empty", scene + 1))?;
                self.ccu.cams[index].paint = pick;
                self.pending[index].keys.extend(route::all_keys());
            }
        }
        if let Some(set) = &body.set {
            let (numbers, switches) = set.pairs();
            for (key, value) in numbers {
                self.ccu.cams[index].paint.set(key, value);
                self.pending[index].keys.insert(key);
            }
            for (key, value) in switches {
                self.ccu.cams[index].paint.set_switch(key, value);
                self.pending[index].keys.insert(key);
            }
        }
        if let Some(name) = &body.name {
            self.ccu.cams[index].name = clean_name(name);
        }
        if let Some(link_set) = &body.link {
            let link = &mut self.ccu.cams[index].link;
            if let Some(value) = &link_set.visca {
                link.visca = value.trim().to_string();
            }
            if let Some(value) = &link_set.model {
                link.model = value.trim().to_ascii_lowercase();
            }
            if let Some(value) = &link_set.cc {
                link.cc = value.trim().to_string();
            }
            if let Some(value) = link_set.cc_channel {
                link.cc_channel = value;
            }
            self.pending[index].keys.extend(route::all_keys());
            self.faults[index].clear();
        }
        if body.resend == Some(true) {
            self.pending[index].keys.extend(route::all_keys());
        }
        if body.auto_white_balance == Some(true) {
            if self.ccu.cams[index].link.visca.trim().is_empty() {
                return Err(format!("CAM {number}: AUTO WB needs the camera's VISCA"));
            }
            self.pending[index].auto_white_balance = true;
        }
        Ok(())
    }

    /// Takes what is to be sent: each camera's link and plan, its pending list emptied. Why: the worker sends them.
    pub fn take_plans(&mut self) -> Vec<(usize, crate::model::Link, Plan)> {
        let mut plans = Vec::new();
        for index in 0..CAMS {
            let pending = std::mem::take(&mut self.pending[index]);
            if pending.keys.is_empty() && !pending.auto_white_balance {
                continue;
            }
            let cam = &self.ccu.cams[index];
            let keys: Vec<&str> = pending.keys.iter().copied().collect();
            let plan = route::plan(&cam.paint, &cam.link, &keys, pending.auto_white_balance);
            if !plan.visca.is_empty() || plan.cc.is_some() {
                plans.push((index, cam.link.clone(), plan));
            }
        }
        plans
    }

    /// Gives the reply of GET /api/ccu. Why: the face and the parameters read it.
    pub fn reply(&self) -> CcuState {
        CcuState {
            rcps: RCPS.iter().zip(&self.ccu.rcp).map(|(id, camera)| RcpState { id: id.to_string(), cam: *camera }).collect(),
            cams: self
                .ccu
                .cams
                .iter()
                .enumerate()
                .map(|(index, camera)| CamState {
                    number: index as u32 + 1,
                    name: camera.name.clone(),
                    paint: camera.paint.clone(),
                    link: camera.link.clone(),
                    scenes: camera.scenes.iter().map(Option::is_some).collect(),
                    via: route::all_keys().into_iter().map(|key| (key.to_string(), route::via(key, &camera.link))).collect(),
                    fault: self.faults[index].clone(),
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
        let mut engine = Engine::new(Ccu::default());
        engine.apply(&parse(&json!({"cam": 3, "set": {"m_gain": 500}})).unwrap()).unwrap();
        assert_eq!(engine.ccu.cams[2].paint.master_gain, 100.0);
        assert!(engine.take_plans().is_empty(), "no link: held");
        engine.apply(&parse(&json!({"cam": 3, "link": {"cc": "http://127.0.0.1:1", "cc_channel": 3}})).unwrap()).unwrap();
        let plans = engine.take_plans();
        assert_eq!(plans.len(), 1);
        assert_eq!(plans[0].2.cc.as_ref().unwrap()["gain"], json!(200.0));
        assert!(engine.take_plans().is_empty(), "sent once");
    }

    /// SCENE store then recall gives the stored paint back; an empty scene is an error.
    #[test]
    fn scenes_store_and_recall() {
        let mut engine = Engine::new(Ccu::default());
        let parsed = |value| parse(&value).unwrap();
        engine.apply(&parsed(json!({"cam": 1, "set": {"iris": 20}}))).unwrap();
        engine.apply(&parsed(json!({"cam": 1, "scene": 2, "store": true}))).unwrap();
        engine.apply(&parsed(json!({"cam": 1, "set": {"iris": 90}}))).unwrap();
        engine.apply(&parsed(json!({"cam": 1, "scene": 2}))).unwrap();
        assert_eq!(engine.ccu.cams[0].paint.iris, 20.0);
        assert!(engine.apply(&parsed(json!({"cam": 1, "scene": 3}))).is_err());
        assert_eq!(engine.reply().cams[0].scenes, vec![false, true, false, false]);
    }

    /// RCP (Remote Control Panel) B picks camera 5; a name is cut to 8 capitals; AUTO WB needs VISCA (Video System Control Architecture).
    #[test]
    fn rcp_pick_name_and_auto_white_balance() {
        let mut engine = Engine::new(Ccu::default());
        engine.apply(&parse(&json!({"rcp": "b", "pick": 5})).unwrap()).unwrap();
        assert_eq!(engine.reply().rcps[1].cam, 5);
        engine.apply(&parse(&json!({"cam": 5, "name": "jib camera left"})).unwrap()).unwrap();
        assert_eq!(engine.ccu.cams[4].name, "JIB CAME");
        assert!(engine.apply(&parse(&json!({"cam": 5, "auto_wb": true})).unwrap()).is_err());
    }

    /// Bad bodies are refused whole.
    #[test]
    fn bad_bodies_are_refused() {
        for body_value in [json!({"cam": 9, "set": {}}), json!({"set": {"iris": 1}}), json!({"cam": 1, "set": {"irs": 1}}), json!({"rcp": "C", "pick": 1}), json!({"rcp": "A"}), json!({"cam": 1, "scene": 5})] {
            assert!(parse(&body_value).is_err(), "{body_value}");
        }
        assert_eq!(parse(&json!({"cam": 1, "set": {"bars": true}})).unwrap().set, Some(PaintSet { bars: Some(true), ..Default::default() }));
    }
}
