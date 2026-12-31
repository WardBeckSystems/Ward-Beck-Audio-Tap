// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin that connects diagnostics to the Tap host: the report, the bundle, the support zip, the NO SOUND check and the log tail.
//!
//! Why a separate file: the host contract (wbs_plugin) is one job, apart from the report. The host calls `plug` when it
//! starts.

use wbs_plugin::reply::query_value;
use wbs_plugin::{json_reply, Plugin, Reply, RouteResult};

/// Diagnostics as a host plugin. Why: the host registers one value for each plugin.
struct Diagnostics;

impl Plugin for Diagnostics {
    wbs_plugin::endpoints!();
    /// Gives the plugin name. Why: the host lists and logs the plugin by this name.
    fn name(&self) -> &'static str {
        "diagnostics"
    }
    /// Writes the start banner (version, OS, port, log, tools found) before the port opens.
    /// Why: each log starts with these facts.
    fn boot(&self) {
        crate::startup_banner();
    }
    /// Answers /api/diagnostics, /api/sound[?clients=1], /api/diagnostics/bundle, /api/support.zip and /api/log[?since=sequence number].
    /// Why: the XTM (Ward-Beck XTM console), the testers and the log view read them.
    fn get(&self, path: &str, query: &str) -> Option<RouteResult> {
        Some(Ok(match path {
            "/api/diagnostics" => json_reply(&crate::report()),
            // ?clients=1 adds who holds each client (sound_clients.rs).
            "/api/sound" if query_value(query, "clients").is_some() => json_reply(&crate::sound::sound_with_clients()),
            "/api/sound" => json_reply(&crate::sound::sound()),
            "/api/diagnostics/bundle" => Reply::Raw(
                200,
                vec![
                    ("Content-Type".into(), "text/plain; charset=utf-8".into()),
                    ("Content-Disposition".into(), format!("attachment; filename=\"ward-beck-tap-{}.txt\"", std::env::consts::OS)),
                ],
                crate::bundle().into_bytes(),
            ),
            "/api/support.zip" => match crate::support::support_zip() {
                Ok(bytes) => Reply::Raw(
                    200,
                    vec![
                        ("Content-Type".into(), "application/zip".into()),
                        ("Content-Disposition".into(), format!("attachment; filename=\"ward-beck-tap-support-{}.zip\"", std::env::consts::OS)),
                    ],
                    bytes,
                ),
                Err(error) => return Some(Err(format!("support zip: {error}"))),
            },
            "/api/log" => {
                let since = query_value(query, "since").and_then(|value| value.parse::<u64>().ok()).unwrap_or(0);
                let (sequence, lines) = wbs_log::tail_since(since, 1000);
                json_reply(&serde_json::json!({"seq": sequence, "lines": lines, "file": wbs_log::log_path().display().to_string()}))
            }
            _ => return None,
        }))
    }
}

/// Plugs diagnostics into the host. Why: the host calls each crate's `plug` when it starts.
pub fn plug() {
    wbs_plugin::register(&Diagnostics);
}
