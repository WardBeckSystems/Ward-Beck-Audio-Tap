// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The entry point of the WARD BECK TAP daemon (the port of `__main__` in ward-beck-audio-tab.py).
//!
//! Why: the Tap is one binary. This file reads the command line, plugs in the plugins, starts them and serves HTTP (HyperText
//! Transfer Protocol).
//!
//! Command-line options:
//!
//!   --check / --test / --self-test       Validate the build and the audio subsystem, then exit.
//!   --abandon / --teardown / --stop      Remove each WBS (Ward-Beck Systems) sink and route, restore the speakers, then exit.
//!   --no-browser / --headless / --daemon Do not open a browser (also WBS_NO_BROWSER=1).
//!   --keep                               Run the Tap as a child and start it again after each exit but an ABANDON (the
//!                                        Windows task; crate::keep).
//!   --local / --local-only / --telemetry Open http://127.0.0.1:<port>, not WBS_LAUNCH_URL.
//!
//!   --profile listen|local|full|lab      The install profile (also WBS_PROFILE, `profile` in tap.json). The default is listen.
//!   --site <folder> | --site off         The XTM (Ward-Beck XTM console) that the port serves (also WBS_SITE / WBS_XTM_DIR, `site` in tap.json,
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

use std::process::exit;
use std::sync::atomic::Ordering;
use std::time::Duration;

mod browser;
mod caller;
mod confirm;
mod http;
mod instance;
mod journal;
mod keep;
mod modules_api;
mod pages;
mod ports_api;
mod rack_link;
mod racks;
mod panels;
mod server;
mod site;
mod sockets;
mod stream;
mod stream_share;
mod tap_page;
mod text_screen;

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

/// Asks each plugin that has a `subcommand` whether these arguments are its own program (build.rs writes the list).
///
/// Why: a plugin can run heavy work in a process apart from the Tap, from the Tap's own executable.
fn subcommand(arguments: &[String]) -> Option<i32> {
    include!(concat!(env!("OUT_DIR"), "/subcommands.rs"))
}

/// Runs the self-test of the shell and then the `check` of each plugin. It exits 0 when all pass, else 1.
///
/// Why: `--check` (the installers and CI) must know that the build is complete before the Tap runs.
fn self_test() -> ! {
    println!("[WARD BECK TAP] Validating configuration and self-test...");
    // The checks of the shell: its page (crate::tap_page, the XTM's rack or the built-in page) and its CORS
    // (Cross-Origin Resource Sharing) guard.
    println!("[WARD BECK TAP] Tap page: {} ({} bytes)", tap_page::TAP_PAGE_SOURCE, http::TAP_HTML.len());
    let mut checks = tap_page::checks(http::TAP_HTML, tap_page::TAP_PAGE_SOURCE);
    checks.push((guard::cors_headers(Some("https://xtm.wbsps.ca")).len() == 5 && !guard::origin_allowed("https://evil.example", guard::policy()), "CORS guard missing"));
    for (ok, message) in checks {
        if !ok {
            eprintln!("AssertionError: {message}");
            exit(1);
        }
    }
    // Then the checks of each plugin (Plugin::check).
    match wbs_plugin::check_all() {
        Ok(lines) => lines.iter().for_each(|line| println!("[WARD BECK TAP] {line}")),
        Err((plugin, check_error)) => {
            eprintln!("AssertionError: {plugin}: {check_error}");
            exit(1);
        }
    }
    println!("[WARD BECK TAP] \u{2714} Self-test passed: WARD BECK TAP is valid, MXL-aware, and deployment-ready.");
    exit(0)
}

/// Opens `url` in the system browser after `delay` (Python launch_browser). It does nothing without a screen.
///
/// Why: a Tap started from the desktop shows its interface at once.
fn launch_browser(url: String, delay: Duration) -> std::thread::JoinHandle<()> {
    wbs_common::spawn_named("browser-open", move || {
        std::thread::sleep(delay);
        if browser::has_screen() {
            browser::open(&url);
        }
    })
}

/// Gives the address that the browser opens at a start, or None when no browser was asked.
fn browser_url(arguments: &[String]) -> Option<String> {
    let has = |names: &[&str]| arguments.iter().any(|argument| names.contains(&argument.as_str()));
    if has(&["--no-browser", "--headless", "--daemon"]) || std::env::var("WBS_NO_BROWSER").unwrap_or_else(|_| "0".into()) == "1" {
        return None;
    }
    // With a site, the XTM is here, offline, on the same origin as the Tap (the XTM's hard-coded localhost).
    if has(&["--local", "--local-only", "--telemetry"]) {
        Some(format!("http://127.0.0.1:{}", util::port()))
    } else if util::site::current().is_some() {
        Some(format!("http://localhost:{}/", util::port()))
    } else {
        Some(std::env::var("WBS_LAUNCH_URL").unwrap_or_else(|_| "https://ward-beck.ca".into()))
    }
}

/// Sets the handlers for Control-C and a service stop on Windows. The shutdown is the same as on Unix.
///
/// Why: signal-hook has no iterator on Windows. Thus the handler sets a flag, and a thread watches the flag.
#[cfg(windows)]
fn install_signal_handlers() {
    use signal_hook::consts::{SIGINT, SIGTERM};
    let hit = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    for signal in [SIGINT, SIGTERM] {
        if let Err(register_error) = signal_hook::flag::register(signal, hit.clone()) {
            eprintln!("[WARN] signal handler {signal} not installed: {register_error}");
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
/// (process id, user id, command line) goes to the log first: a Tap that stopped by itself must say who stopped it (Tap #40).
#[cfg(unix)]
fn install_signal_handlers() {
    use signal_hook::consts::{SIGINT, SIGTERM};
    use signal_hook::iterator::{exfiltrator::WithOrigin, SignalsInfo};
    let mut signals = match SignalsInfo::<WithOrigin>::new([SIGTERM, SIGINT]) {
        Ok(signals) => signals,
        Err(signals_error) => {
            eprintln!("[WARN] signal handlers not installed: {signals_error}");
            return;
        }
    };
    wbs_common::spawn_named("signals", move || {
        for origin in signals.forever() {
            let from = origin.process.as_ref().map(|sender| sender.pid);
            if origin.signal == SIGTERM && from.is_some_and(racks::child::only_taken_over) {
                wbs_log::information("processes", "the supervisor ran itself again: this process runs on");
                continue;
            }
            wbs_log::warn("stop", &signal_sender(&origin));
            stop_and_exit();
        }
    });
}

/// Says which signal came and who sent it: "SIGTERM from pid 1234 uid 1000 (systemctl --user stop …)".
///
/// Why: the journal must show the cause of a stop; without it a Tap that exited 0 cannot be traced (Tap #40).
#[cfg(unix)]
fn signal_sender(origin: &signal_hook::low_level::siginfo::Origin) -> String {
    let name = match origin.signal {
        signal_hook::consts::SIGTERM => "SIGTERM",
        signal_hook::consts::SIGINT => "SIGINT",
        _ => "signal",
    };
    match &origin.process {
        Some(sender) => {
            let command_line = std::fs::read(format!("/proc/{}/cmdline", sender.pid))
                .map(|bytes| String::from_utf8_lossy(&bytes).replace('\0', " ").trim().to_string())
                .unwrap_or_default();
            let command_line = if command_line.is_empty() { "gone".to_string() } else { command_line };
            format!("{name} from pid {} uid {} ({command_line}, {:?}): stopping", sender.pid, sender.uid, origin.cause)
        }
        None => format!("{name} ({:?}, sender unknown): stopping", origin.cause),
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

/// Writes to the log which network adapters the Tap keeps off, such as Wi-Fi. Why not in a rack: one line for the Tap, and
/// not one for each of its processes.
fn log_adapter_warnings(mode: &racks::Mode) {
    if !matches!(mode, racks::Mode::Rack(_)) {
        wbs_net::log_warnings();
    }
}

/// Reads the options, plugs in the plugins, binds the port and serves HTTP until the Tap stops.
///
/// Why: this is the binary's entry point.
fn main() {
    // Before the first line of the log: a test never runs this function (wbs_log::test_folder).
    wbs_log::declare_no_test();
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let has = |names: &[&str]| arguments.iter().any(|argument| names.contains(&argument.as_str()));

    // A plugin's own program (a picture converter) is not a Tap either: its plugin runs it and gives the exit code.
    if let Some(code) = subcommand(&arguments) {
        exit(code);
    }
    // The text screen is not a Tap either: it reads a running one (user, 2026-12-22: the TUI on Windows, Linux and macOS).
    if has(&["--tui", "tui"]) {
        exit(text_screen::run(&arguments));
    }
    // The keeper is not a Tap: it only starts one and waits for it.
    if has(&["--keep"]) {
        exit(keep::run(&arguments));
    }
    // The process mode first: plug_all asks it for each plugin (crate::racks).
    let mode = racks::initialise(&arguments);
    // The supervisor runs from its named link (ward-beck-supervisor, same process id) and names its main thread.
    if mode == racks::Mode::Supervisor {
        // Its big blocks (the racks' answers it passes on) go back to the OS at their free (Ward-Beck-Audio-Tap#31).
        wbs_common::heap::fix_mmap_threshold(wbs_common::heap::SUPERVISOR_MMAP_THRESHOLD);
        racks::supervisor::execute_named();
        racks::child::name_process("supervisor");
    }
    if let racks::Mode::Rack(rack) = &mode {
        racks::child::name_process(rack);
        racks::child::prepare(rack);
    }
    // The install profile is first, because the plugins read its gates when they start.
    util::profile::initialise(&arguments);
    log_adapter_warnings(&mode);
    // The site (an XTM dist/) that the port serves, if there is one.
    util::site::initialise(&arguments);
    // Which page /tap serves, for /api/status and /api/diagnostics.
    util::tap_page::set(tap_page::TAP_PAGE_SOURCE);
    // One Tap for each user and port: use the one that runs, or replace it (crate::instance). Before anything starts.
    let once = has(&["--check", "--test", "--self-test", "--abandon", "--teardown", "--stop"]);
    if !once && !matches!(mode, racks::Mode::Rack(_)) {
        match instance::claim(&arguments) {
            instance::Next::Run => {}
            instance::Next::Join(joined) => {
                if let Some(url) = browser_url(&arguments).filter(|_| std::env::var_os("WBS_FOLLOWED").is_none()) {
                    println!("[WARD BECK TAP] Launching live broadcast visualizer: {url}");
                    let _ = launch_browser(url, Duration::ZERO).join();
                }
                instance::follow(joined, &arguments);
            }
            instance::Next::Leave(code) => exit(code),
        }
    }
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
    // The command journal hears the plugins from their start (the supervisor has none, and hears the pages itself).
    journal::listen();
    // What the players really play goes to the as-run log. The first player that starts in this process starts its writer.
    wbs_as_run::provide_writer(wbs_as_run_log::start);
    // Gives the freed memory that malloc keeps back to the OS, in each process (Ward-Beck-Audio-Tap#20).
    wbs_common::heap::start();
    // A rack: its stand-ins and finders after the plug-in, then its private port. It never opens a browser.
    if let racks::Mode::Rack(rack) = &mode {
        racks::child::after_plug(rack);
        wbs_plugin::boot_all();
        wbs_common::spawn_named("log-summary", wbs_log::client_summary_loop);
        let names: Vec<&str> = wbs_plugin::plugins().iter().map(|plugin| plugin.name()).collect();
        wbs_log::information("start", &format!("bucket {rack} (pid {}): plugins: {}", std::process::id(), names.join(" ")));
        wbs_common::demand::enable();
        racks::child::serve(rack);
        services::patchbay().abandon_ship();
        // not a plain return: the accept loop ends on a stop, and the exit must wait for the exit holds (Tap #120)
        http::quit(0);
    }
    // The start-up text of each plugin (the banner of the diagnostics).
    wbs_plugin::boot_all();
    wbs_common::spawn_named("log-summary", wbs_log::client_summary_loop);
    let names: Vec<&str> = wbs_plugin::plugins().iter().map(|plugin| plugin.name()).collect();
    if racks::is_supervisor() {
        wbs_log::information("start", &format!("supervisor (pid {}): one process for each bucket: {}", std::process::id(), racks::plan::racks().join(" ")));
    } else {
        wbs_log::information("start", &format!("plugins: {}", names.join(" ")));
    }
    // Work only while something needs the Tap (a page, a LOGIC program, a transmitter on). WBS_IDLE_SECS=0 disables this.
    wbs_common::demand::enable();

    // A follower that took over opened the browser when it joined.
    if let Some(url) = browser_url(&arguments).filter(|_| std::env::var_os("WBS_FOLLOWED").is_none()) {
        println!("[WARD BECK TAP] Launching live broadcast visualizer: {url}");
        launch_browser(url, Duration::from_millis(400));
    }

    // As in Python: a bind failure stops here, before the serve_forever try/finally.
    let server = match http::bind() {
        Ok(listener) => listener,
        Err(bind_error) => {
            eprintln!("OSError: {bind_error}");
            exit(1);
        }
    };
    // The port answers now. The applications start behind it: here (one process), or in one child for each rack.
    // A route waits on the state lock until they have started.
    if racks::is_supervisor() {
        racks::supervisor::start(&arguments);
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
