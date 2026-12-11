// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The pipeline inspector plugs in /api/pipeline* and offers its reports.

use serde_json::Value;
use wbs_plugin::{json_reply, services, Plugin, RouteResult};

struct Pipeline;

/// The four layers, with the MXL engine's telemetry when an engine is plugged in.
pub fn full() -> Value {
    crate::inspect_full_pipeline(Some(services::mxl().telemetry()))
}

impl Plugin for Pipeline {
    wbs_plugin::endpoints!();
    fn name(&self) -> &'static str {
        "pipeline"
    }
    /// `--check`: the three layers answer (ALSA cards counted).
    fn check(&self) -> Result<String, String> {
        let pipe = wbs_plugin::services::pipeline().inspect_full();
        let cards = &pipe["layers"]["layer1_kernel_hardware"]["telemetry"]["card_count"];
        Ok(format!("3-Layer Linux Audio Pipeline online (ALSA cards: {}).", wbs_pyshim::str_of(cards)))
    }
    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        Some(Ok(json_reply(&match path {
            "/api/pipeline" => full(),
            "/api/pipeline/alsa" => crate::inspect_alsa(),
            "/api/pipeline/pipewire" => crate::inspect_pipewire(),
            _ => return None,
        })))
    }
}

impl services::Pipeline for Pipeline {
    fn inspect_full(&self) -> Value {
        full()
    }
    fn inspect_aoip(&self, use_cache: bool) -> Value {
        crate::inspect_aoip(use_cache)
    }
}

/// Plug the pipeline inspector into the host.
pub fn plug() {
    wbs_plugin::register(&Pipeline);
    services::provide_pipeline(Box::new(Pipeline));
}
