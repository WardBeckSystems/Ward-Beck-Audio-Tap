// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin that connects the pipeline inspector to the Tap host: the /api/pipeline* routes and the
//! `services::Pipeline` service.
//!
//! Why a separate file: the host contract (wbs_plugin) is one job, apart from the reports. The host calls `plug`
//! when it starts.

use serde_json::Value;
use wbs_plugin::{json_reply, services, Plugin, RouteResult};

/// The pipeline inspector as a host plugin. Why: the host registers one value for each plugin.
struct Pipeline;

/// Gives the four layers, with the MXL (Media eXchange Layer) engine's telemetry when an MXL engine is plugged in.
///
/// Why: GET /api/pipeline and the service both give this report.
pub fn full() -> Value {
    crate::inspect_full_pipeline(Some(services::mxl().telemetry()))
}

impl Plugin for Pipeline {
    wbs_plugin::endpoints!();
    /// Gives the plugin name. Why: the host lists and logs the plugin by this name.
    fn name(&self) -> &'static str {
        "pipeline"
    }
    /// Answers `--check`: the layers answer, and the ALSA (Advanced Linux Sound Architecture) cards are counted.
    ///
    /// Why: the `--check` command shows that the inspector works on this machine.
    fn check(&self) -> Result<String, String> {
        let pipe = wbs_plugin::services::pipeline().inspect_full();
        let cards = &pipe["layers"]["layer1_kernel_hardware"]["telemetry"]["card_count"];
        Ok(format!("3-Layer Linux Audio Pipeline online (ALSA cards: {}).", wbs_values::text_of(cards)))
    }
    /// Answers GET /api/pipeline, /api/pipeline/alsa and /api/pipeline/pipewire.
    ///
    /// Why: the XTM (Ward-Beck XTM console) pipeline view reads the layers by these paths.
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
    /// Gives the full report. Why: other plugins and `--check` read the pipeline through this service.
    fn inspect_full(&self) -> Value {
        full()
    }
    /// Gives the AoIP layer. Why: other plugins read the AoIP devices through this service.
    fn inspect_aoip(&self, use_cache: bool) -> Value {
        crate::inspect_aoip(use_cache)
    }
}

/// Plugs the pipeline inspector into the host: its routes and its service.
///
/// Why: the host calls each crate's `plug` when it starts.
pub fn plug() {
    wbs_plugin::register(&Pipeline);
    services::provide_pipeline(Box::new(Pipeline));
}
