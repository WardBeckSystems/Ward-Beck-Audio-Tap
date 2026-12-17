// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The entry point of the WARD BECK TAP daemon (the port of `__main__` in ward-beck-audio-tab.py).
//!
//! Why: the Tap is one binary. This file reads the command line, plugs in the plugins, starts them and serves HTTP.
//!
//! Command-line options:
//!
//!   --check / --test / --self-test       Validate the build and the audio subsystem, then exit.
//!   --abandon / --teardown / --stop      Remove each WBS sink and route, restore the speakers, then exit.
//!   --no-browser / --headless / --daemon Do not open a browser (also WBS_NO_BROWSER=1).
//!   --keep                               Run the Tap as a child and start it again after each exit but an ABANDON (the
//!                                        Windows task; crate::keep).
//!   --local / --local-only / --telemetry Open http://127.0.0.1:<port>, not WBS_LAUNCH_URL.
//!
//!   --profile listen|local|full|lab      The install profile (also WBS_PROFILE, `profile` in tap.json). The default is full.
//!   --site <dir> | --site off            The XTM that the port serves (also WBS_SITE / WBS_XTM_DIR, `site` in tap.json,
//!                                        site/ or xtm/ beside the binary, site/ in the data folder; see wbs_common::site).
//!                                        With a site, / is the XTM and /tap is the Tap page. Without a site, / is the Tap page.
//!
//! Environment: WBS_PROFILE, WBS_CONFIG (tap.json in a different folder), WBS_PORT, WBS_SHM_BASE, WBS_LAUNCH_URL,
//! WBS_NO_BROWSER, WBS_DRY_RUN (see apps/patchbay), WBS_IDLE_SECS (wbs_common::demand),
//! WBS_HTTP_WORKERS / WBS_HTTP_STREAMS (server.rs), WBS_PROCESSES=racks|one (crate::racks, docs/PROCESSES.md).
//!
//! Processes: with WBS_PROCESSES=racks (the default on Linux) this process is the supervisor: it owns the port and
//! starts one child of this binary for each rack (`--rack <name>`, crate::racks). With `one` (the default on
//! Windows and macOS, and for --check / --abandon) the whole Tap runs in this process, as before.
//!
//! The port answers first. The applications start after it, in the background (XTM #36).
//!
//! The host plugs in each application (`plug_all`), starts them in that order and serves HTTP. The host knows the
//! applications only to plug them in and for the self-test.

use std::process::{exit, Command, Stdio};
use std::sync::atomic::Ordering;
use std::time::Duration;

mod http;
mod keep;
mod pages;
mod racks;
mod panels;
mod server;
mod site;
mod sockets;
mod stream;
mod stream_share;
mod tap_page;

use wbs_common::{self as util, guard};
use wbs_plugin::services;

/// Plugs in each plugin. The list is the host's [dependencies]: build.rs finds the `plug()` of each one. Each call
/// asks crate::racks::plugs first: all plugins in one process, those of its rack in a rack, none in the supervisor.
///
/// Why: a module goes into the Tap, or out of it, in one place: its line in Cargo.toml (its rack: host/racks.toml).
/// The order is the start-up order. The patchbay makes the WBS buses before discovery, the AoIP listener and the
/// AES67 transmitters start.
fn plug_all() {
    include!(concat!(env!("OUT_DIR"), "/plug_all.rs"));
}

/// Runs the self-test of the shell and then the `check` of each plugin. It exits 0 when all pass, else 1.
///
/// Why: `--check` (the installers and CI) must know that the build is complete before the Tap runs.
fn self_test() -> ! {
    println!("[WARD BECK TAP] Validating configuration and self-test...");
    // The checks of the shell: its page (crate::tap_page, the XTM's rack or the built-in page) and its CORS guard.
    println!("[WARD BECK TAP] Tap page: {} ({} bytes)", tap_page::TAP_PAGE_SOURCE, http::TAP_HTML.len());
    let mut checks = tap_page::checks(http::TAP_HTML, tap_page::TAP_PAGE_SOURCE);
    checks.push((guard::cors_headers(Some("https://xtm.wbsps.ca")).len() == 5 && !guard::origin_allowed("https://evil.example", guard::policy()), "CORS guard missing"));
    for (ok, msg) in checks {
        if !ok {
            eprintln!("AssertionError: {msg}");
            exit(1);
        }
    }
    // Then the checks of each plugin (Plugin::check).
    match wbs_plugin::check_all() {
        Ok(lines) => lines.iter().for_each(|l| println!("[WARD BECK TAP] {l}")),
        Err((p, e)) => {
            eprintln!("AssertionError: {p}: {e}");
            exit(1);
        }
    }
    println!("[WARD BECK TAP] \u{2714} Self-test passed: WARD BECK TAP is valid, MXL-aware, and deployment-ready.");
    exit(0)
}

/// Opens `url` in the system browser after `delay` (Python launch_browser). It does nothing without a display.
///
/// Why: a Tap started from the desktop shows its interface at once.
fn launch_browser(url: String, delay: Duration) {
    wbs_common::spawn_named("browser-open", move || {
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
                wbs_common::spawn_named("browser-wait", move || {
                    let _ = c.wait();
                })
            });
    });
}

/// Sets the handlers for Ctrl-C and a service stop on Windows. The shutdown is the same as on Unix.
///
/// Why: signal-hook has no iterator on Windows. Thus the handler sets a flag, and a thread watches the flag.
#[cfg(windows)]
fn install_signal_handlers() {
    use signal_hook::consts::{SIGINT, SIGTERM};
    let hit = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    for sig in [SIGINT, SIGTERM] {
        if let Err(e) = signal_hook::flag::register(sig, hit.clone()) {
            eprintln!("[WARN] signal handler {sig} not installed: {e}");
        }
    }
    wbs_common::spawn_named("signals", move || loop {
        if hit.load(Ordering::SeqCst) {
            stop_and_exit();
        }
        std::thread::sleep(Duration::from_millis(200));
    });
}

/// Sets the handlers for SIGTERM and SIGINT: log who sent it, set the shutdown flag, abandon ship, exit 0 (Python
/// handle_sigterm).
///
/// Why: a stop must remove the WBS sinks and routes, so that the speakers work again without the Tap. The sender
/// (pid, uid, command line) goes to the log first: a Tap that stopped by itself must say who stopped it (Tap #40).
#[cfg(unix)]
fn install_signal_handlers() {
    use signal_hook::consts::{SIGINT, SIGTERM};
    use signal_hook::iterator::{exfiltrator::WithOrigin, SignalsInfo};
    let mut signals = match SignalsInfo::<WithOrigin>::new([SIGTERM, SIGINT]) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("[WARN] signal handlers not installed: {e}");
            return;
        }
    };
    wbs_common::spawn_named("signals", move || {
        if let Some(o) = signals.forever().next() {
            wbs_log::warn("stop", &signal_sender(&o));
            stop_and_exit();
        }
    });
}

/// Says which signal came and who sent it: "SIGTERM from pid 1234 uid 1000 (systemctl --user stop …)".
///
/// Why: the journal must show the cause of a stop; without it a Tap that exited 0 cannot be traced (Tap #40).
#[cfg(unix)]
fn signal_sender(o: &signal_hook::low_level::siginfo::Origin) -> String {
    let name = match o.signal {
        signal_hook::consts::SIGTERM => "SIGTERM",
        signal_hook::consts::SIGINT => "SIGINT",
        _ => "signal",
    };
    match &o.process {
        Some(p) => {
            let cmd = std::fs::read(format!("/proc/{}/cmdline", p.pid))
                .map(|b| String::from_utf8_lossy(&b).replace('\0', " ").trim().to_string())
                .unwrap_or_default();
            let cmd = if cmd.is_empty() { "gone".to_string() } else { cmd };
            format!("{name} from pid {} uid {} ({cmd}, {:?}): stopping", p.pid, p.uid, o.cause)
        }
        None => format!("{name} ({:?}, sender unknown): stopping", o.cause),
    }
}

/// Stops the Tap and exits 0: the supervisor stops each rack (each removes its own sinks and routes), a rack or the
/// one process abandons ship itself. Why: a stop of the service must leave no process and no WBS sink behind.
fn stop_and_exit() -> ! {
    if racks::rack().is_some() {
        racks::child::stop();
    }
    util::shutdown_flag().store(true, Ordering::SeqCst);
    if racks::is_supervisor() {
        racks::supervisor::stop_all();
    } else {
        services::patchbay().abandon_ship();
    }
    http::quit(0)
}

/// Reads the options, plugs in the plugins, binds the port and serves HTTP until the Tap stops.
///
/// Why: this is the binary's entry point.
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |names: &[&str]| args.iter().any(|a| names.contains(&a.as_str()));

    // The keeper is not a Tap: it only starts one and waits for it.
    if has(&["--keep"]) {
        exit(keep::run(&args));
    }
    // The process mode first: plug_all asks it for each plugin (crate::racks).
    let mode = racks::init(&args);
    // The supervisor runs from its named link (ward-beck-supervisor, same PID) and names its main thread.
    if mode == racks::Mode::Supervisor {
        // Its big blocks (the racks' answers it passes on) go back to the OS at their free (Ward-Beck-Audio-Tap#31).
        wbs_common::heap::fix_mmap_threshold(wbs_common::heap::SUPERVISOR_MMAP_THRESHOLD);
        racks::supervisor::exec_named();
        racks::child::name_process("supervisor");
    }
    if let racks::Mode::Rack(r) = &mode {
        racks::child::name_process(r);
        racks::child::prepare(r);
    }
    // The install profile is first, because the plugins read its gates when they start.
    util::profile::init(&args);
    // The site (an XTM dist/) that the port serves, if there is one.
    util::site::init(&args);
    // Which page /tap serves, for /api/status and /api/diagnostics.
    util::tap_page::set(tap_page::TAP_PAGE_SOURCE);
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
    // Gives the freed memory that malloc keeps back to the OS, in each process (Ward-Beck-Audio-Tap#20).
    wbs_common::heap::start();
    // A rack: its stand-ins and finders after the plug-in, then its private port. It never opens a browser.
    if let racks::Mode::Rack(r) = &mode {
        racks::child::after_plug(r);
        wbs_plugin::boot_all();
        wbs_common::spawn_named("log-summary", wbs_log::client_summary_loop);
        let names: Vec<&str> = wbs_plugin::plugins().iter().map(|p| p.name()).collect();
        wbs_log::info("start", &format!("bucket {r} (pid {}): plugins: {}", std::process::id(), names.join(" ")));
        wbs_common::demand::enable();
        racks::child::serve(r);
        services::patchbay().abandon_ship();
        return;
    }
    // The start-up text of each plugin (the banner of the diagnostics).
    wbs_plugin::boot_all();
    wbs_common::spawn_named("log-summary", wbs_log::client_summary_loop);
    let names: Vec<&str> = wbs_plugin::plugins().iter().map(|p| p.name()).collect();
    if racks::is_supervisor() {
        wbs_log::info("start", &format!("supervisor (pid {}): one process for each bucket: {}", std::process::id(), racks::plan::racks().join(" ")));
    } else {
        wbs_log::info("start", &format!("plugins: {}", names.join(" ")));
    }
    // Work only while something needs the Tap (a page, a LOGIC program, a transmitter on). WBS_IDLE_SECS=0 disables this.
    wbs_common::demand::enable();

    let no_browser = has(&["--no-browser", "--headless", "--daemon"])
        || std::env::var("WBS_NO_BROWSER").unwrap_or_else(|_| "0".into()) == "1";
    if !no_browser {
        let mut target_url = std::env::var("WBS_LAUNCH_URL").unwrap_or_else(|_| "https://ward-beck.ca".into());
        // With a site, the XTM is here, offline, on the same origin as the Tap (the XTM's hard-coded localhost).
        if util::site::current().is_some() {
            target_url = format!("http://localhost:{}/", util::port());
        }
        if has(&["--local", "--local-only", "--telemetry"]) {
            target_url = format!("http://127.0.0.1:{}", util::port());
        }
        println!("[WARD BECK TAP] Launching live broadcast visualizer: {target_url}");
        launch_browser(target_url, Duration::from_millis(400));
    }

    // As in Python: a bind failure stops here, before the serve_forever try/finally.
    let server = match http::bind() {
        Ok(s) => s,
        Err(e) => {
            eprintln!("OSError: {e}");
            exit(1);
        }
    };
    // The port answers now. The applications start behind it: here (one process), or in one child for each rack.
    // A route waits on the state lock until they have started.
    if racks::is_supervisor() {
        racks::supervisor::start(&args);
        wbs_common::spawn_named("racks-pulse", racks::forward::pulse);
    } else {
        wbs_common::spawn_named("start-all", wbs_plugin::start_all);
    }
    println!(
        "[WARD BECK TAP] HTML Router & Multi-Source VU Bridge running at: http://127.0.0.1:{}",
        util::port()
    );
    println!("[WARD BECK TAP] Live VU meters & MXL Continuous Ring Buffers active. Signal Tap online.");
    http::serve_panels();
    http::serve(server);
    // The accept loop only ends on a stop. A stop that was asked (signal handler, POST /api/abandon) tears down and
    // exits from its own thread with its own code: wait for it here. Exiting 0 here would race the ABANDON's exit 75,
    // and systemd (Restart=always) would bring an abandoned Tap back (Tap #40).
    if util::shutdown_flag().load(Ordering::SeqCst) {
        loop {
            std::thread::park();
        }
    }
    // Ending without a stop is a fault: log it and exit 1 (Tap #40).
    wbs_log::error("stop", "the HTTP server stopped without a stop being asked: exiting 1");
    if racks::is_supervisor() {
        racks::supervisor::stop_all();
    }
    services::patchbay().abandon_ship();
    http::quit(1)
}
