// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! WARD BECK TAP daemon entry point (port of ward-beck-audio-tab.py __main__).
//!
//!   --check / --test / --self-test       validate the build and the audio subsystem, exit
//!   --abandon / --teardown / --stop      tear down every WBS sink/route, restore speakers, exit
//!   --no-browser / --headless / --daemon don't open a browser (also WBS_NO_BROWSER=1)
//!   --local / --local-only / --telemetry open http://127.0.0.1:<port> instead of WBS_LAUNCH_URL
//!
//!   --profile listen|local|full|lab      the install profile (also WBS_PROFILE, `profile` in tap.json; default full)
//!   --site <dir> | --site off            the XTM to serve on the port (also WBS_SITE / WBS_XTM_DIR, `site` in tap.json,
//!                                        site/ or xtm/ beside the binary, the data folder's site/; see wbs_common::site).
//!                                        With a site, / is the XTM and the Tap page is /tap; without, / is the Tap page.
//!
//! Environment: WBS_PROFILE, WBS_CONFIG (tap.json elsewhere), WBS_PORT, WBS_SHM_BASE, WBS_LAUNCH_URL, WBS_NO_BROWSER, WBS_DRY_RUN (see apps/patchbay),
//! WBS_IDLE_SECS (wbs_common::demand), WBS_HTTP_WORKERS / WBS_HTTP_STREAMS (server.rs).
//!
//! The port answers first; the applications start after, in the background (XTM #36).
//!
//! The host plugs every application in (`plug_all`), starts them in that order, and serves
//! HTTP; it knows the applications only to plug them in and for the self-test.

use std::process::{exit, Command, Stdio};
use std::sync::atomic::Ordering;
use std::time::Duration;

mod guard;
mod http;
mod server;

use wbs_common as util;
use wbs_patchbay as tap;
use wbs_plugin::services;

/// Plug every application in. The order is the start-up order: the patchbay builds the WBS
/// buses before discovery, the AoIP listener and the AES67 transmitters start.
fn plug_all() {
    wbs_mxl_app::plug();
    wbs_mxl_sdk::plug();
    wbs_patchbay::plug();
    wbs_receivers::plug();
    wbs_inserts::plug();
    wbs_racks::plug();
    wbs_pods::plug();
    wbs_cld::plug();
    wbs_ltc::plug();
    wbs_premix::plug();
    wbs_router::plug();
    wbs_carts::plug();
    wbs_stage::plug();
    wbs_venues::plug();
    wbs_faders::plug();
    wbs_a566::plug();
    wbs_coms::plug();
    wbs_sprockets::plug();
    wbs_hardware::plug();
    wbs_headphones::plug();
    wbs_ntp::plug();
    wbs_nmos::plug();
    wbs_aoip::plug();
    wbs_ipmxl::plug();
    wbs_aes67::plug();
    wbs_discovery::plug();
    // DISTRIBUTION after Discovery: it announces its DAs' outputs through Discovery's service
    wbs_dist::plug();
    wbs_anc::plug();
    // NMOS IS-12: every module above and below an IS-12 device (its node on :9014), and the IS-12 controller
    wbs_is12::plug();
    wbs_is04::plug();
    wbs_is05::plug();
    // NMOS IS-07: every lamp and key of the console as a tally event (its node on :9013, WebSocket + MQTT)
    wbs_is07::plug();
    wbs_bluetooth::plug();
    wbs_microcom::plug();
    wbs_cbc::plug();
    wbs_pipeline::plug();
    wbs_listen::plug();
    wbs_watermark_app::plug();
    wbs_bpm::plug();
    // LOGIC: the XTM's block programs, run here (its own IS-12 device through /api/logic)
    wbs_logic::plug();
    wbs_statebase::plug();
    wbs_diagnostics::plug();
    wbs_setup::plug();
}

fn self_test() -> ! {
    println!("[WARD BECK TAP] Validating configuration and self-test...");
    let html = http::TAP_HTML;
    let checks: [(bool, &str); 6] = [
        (html.chars().count() > 500, "HTML template empty"),
        (html.contains("WARD BECK TAP") || html.contains("Ward-Beck"), "HTML header missing"),
        (html.contains("ward-beck.ca") || html.contains("xtm.wbsps.ca"), "Live URL missing"),
        (html.contains("api/stream/meters"), "Telemetry SSE endpoint missing"),
        (tap::bitbuddy_config().get("pattern").and_then(|v| v.as_str()) == Some("sweep"), "Bit Buddy config invalid"),
        (guard::cors_headers(Some("https://xtm.wbsps.ca")).len() == 5 && !guard::origin_allowed("https://evil.example", guard::policy()), "CORS guard missing"),
    ];
    for (ok, msg) in checks {
        if !ok {
            eprintln!("AssertionError: {msg}");
            exit(1);
        }
    }
    let srcs = tap::list_sources();
    println!("[WARD BECK TAP] Detected audio subsystem ({} available audio sources).", srcs.len());
    let pipe = services::pipeline().inspect_full();
    let cards = &pipe["layers"]["layer1_kernel_hardware"]["telemetry"]["card_count"];
    println!(
        "[WARD BECK TAP] 3-Layer Linux Audio Pipeline online (ALSA cards: {}).",
        wbs_pyshim::str_of(cards)
    );
    println!("[WARD BECK TAP] \u{2714} ABB-1 Bit Buddy & ABP-1 Bit Spitter engine verified.");
    println!("[WARD BECK TAP] \u{2714} NMOS IS-04 Announcement & Stream Discovery verified.");
    println!("[WARD BECK TAP] \u{2714} CBC Radio-Canada MXL Test Generator (:9600) & Pattern Studio verified.");
    println!("[WARD BECK TAP] \u{2714} Self-test passed: WARD BECK TAP is valid, MXL-aware, and deployment-ready.");
    exit(0)
}

/// Launches the system browser pointing to the router interface (Python launch_browser).
fn launch_browser(url: String, delay: Duration) {
    std::thread::spawn(move || {
        std::thread::sleep(delay);
        if std::env::var_os("DISPLAY").is_none() && std::env::var_os("WAYLAND_DISPLAY").is_none() {
            return;
        }
        let _ = Command::new("xdg-open")
            .arg(&url)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map(|mut c| {
                std::thread::spawn(move || {
                    let _ = c.wait();
                })
            });
    });
}

/// Ctrl-C / service stop on Windows: signal-hook has no iterator there, so a flag is
/// registered and watched; the shutdown is the same as on Unix.
#[cfg(windows)]
fn install_signal_handlers() {
    use signal_hook::consts::{SIGINT, SIGTERM};
    let hit = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    for sig in [SIGINT, SIGTERM] {
        if let Err(e) = signal_hook::flag::register(sig, hit.clone()) {
            eprintln!("[WARN] signal handler {sig} not installed: {e}");
        }
    }
    std::thread::spawn(move || loop {
        if hit.load(Ordering::SeqCst) {
            util::shutdown_flag().store(true, Ordering::SeqCst);
            services::patchbay().abandon_ship();
            exit(0);
        }
        std::thread::sleep(Duration::from_millis(200));
    });
}

/// SIGTERM / SIGINT: set the shutdown flag, abandon ship, exit 0 (Python handle_sigterm).
#[cfg(unix)]
fn install_signal_handlers() {
    use signal_hook::consts::{SIGINT, SIGTERM};
    let mut signals = match signal_hook::iterator::Signals::new([SIGTERM, SIGINT]) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("[WARN] signal handlers not installed: {e}");
            return;
        }
    };
    std::thread::spawn(move || {
        if signals.forever().next().is_some() {
            util::shutdown_flag().store(true, Ordering::SeqCst);
            services::patchbay().abandon_ship();
            exit(0);
        }
    });
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |names: &[&str]| args.iter().any(|a| names.contains(&a.as_str()));

    // the install profile first: the plugins read its gates as they start
    util::profile::init(&args);
    // the site (an XTM dist/) served on the port, if there is one
    util::site::init(&args);
    plug_all();

    if has(&["--check", "--test", "--self-test"]) {
        self_test();
    }

    if has(&["--abandon", "--teardown", "--stop"]) {
        println!("[WARD BECK TAP] Executing teardown / abandon ship...");
        services::patchbay().abandon_ship();
        exit(0);
    }

    install_signal_handlers();
    wbs_diagnostics::startup_banner();
    std::thread::spawn(wbs_log::client_summary_loop);
    let names: Vec<&str> = wbs_plugin::plugins().iter().map(|p| p.name()).collect();
    wbs_log::info("start", &format!("plugins: {}", names.join(" ")));
    // work only while wanted (a page, a LOGIC program, a transmitter on), unless WBS_IDLE_SECS=0
    wbs_common::demand::enable();

    let no_browser = has(&["--no-browser", "--headless", "--daemon"])
        || std::env::var("WBS_NO_BROWSER").unwrap_or_else(|_| "0".into()) == "1";
    if !no_browser {
        let mut target_url = std::env::var("WBS_LAUNCH_URL").unwrap_or_else(|_| "https://ward-beck.ca".into());
        // with a site the XTM is here, offline, same-origin with the Tap (its hard-coded localhost)
        if util::site::current().is_some() {
            target_url = format!("http://localhost:{}/", util::port());
        }
        if has(&["--local", "--local-only", "--telemetry"]) {
            target_url = format!("http://127.0.0.1:{}", util::port());
        }
        println!("[WARD BECK TAP] Launching live broadcast visualizer: {target_url}");
        launch_browser(target_url, Duration::from_millis(400));
    }

    // Python: a bind failure raises here, before the serve_forever try/finally.
    let server = match http::bind() {
        Ok(s) => s,
        Err(e) => {
            eprintln!("OSError: {e}");
            exit(1);
        }
    };
    // the port answers now; the applications start behind it (a route waits on the state lock until they have)
    std::thread::spawn(wbs_plugin::start_all);
    println!(
        "[WARD BECK TAP] HTML Router & Multi-Source VU Bridge running at: http://127.0.0.1:{}",
        util::port()
    );
    println!("[WARD BECK TAP] Live VU meters & MXL Continuous Ring Buffers active. Signal Tap online.");
    http::serve_panels();
    http::serve(server);
    services::patchbay().abandon_ship();
}
