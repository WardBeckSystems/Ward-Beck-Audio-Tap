// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Opens an address in the machine's browser, with the command of the operating system.
//!
//! Why: the start of the Tap and the keys of the text screen open pages. One place holds the command of each system, so
//! that both work on Linux, macOS and Windows (Ward-Beck-Audio-Tap#130).

use std::process::{Command, Stdio};

/// Says if a browser window can show. Only Linux and the other free Unix systems have a session with no screen: there
/// DISPLAY or WAYLAND_DISPLAY says that a screen is present. Windows and macOS always have one.
pub fn has_screen() -> bool {
    screen_present(cfg!(all(unix, not(target_os = "macos"))), |name| std::env::var_os(name).is_some())
}

/// The rule of [`has_screen`]. Why: a test gives the system and the variables.
fn screen_present(needs_variable: bool, is_set: impl Fn(&str) -> bool) -> bool {
    !needs_variable || is_set("DISPLAY") || is_set("WAYLAND_DISPLAY")
}

/// Gives the command that opens `address`.
#[cfg(target_os = "windows")]
fn command(address: &str) -> Command {
    use std::os::windows::process::CommandExt;
    // `start` is part of the Windows command interpreter. The quotes keep an `&` of the address from ending the
    // command; "" is the window title.
    let mut command = Command::new("cmd");
    command.raw_arg(format!("/D /C start \"\" \"{}\"", address.replace('"', "")));
    command
}

/// Gives the command that opens `address`.
#[cfg(not(target_os = "windows"))]
fn command(address: &str) -> Command {
    let mut command = Command::new(if cfg!(target_os = "macos") { "open" } else { "xdg-open" });
    command.arg(address);
    command
}

/// Starts the browser on `address` and does not wait for it. A thread collects the command when it ends.
///
/// Why: the output of the command must not write over the text screen, and no dead process stays behind.
pub fn open(address: &str) {
    let started = command(address).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
    if let Ok(mut child) = started {
        wbs_common::spawn_named("browser-wait", move || {
            let _ = child.wait();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_system_with_display_variables_can_lack_a_screen() {
        assert!(screen_present(false, |_| false), "Windows and macOS");
        assert!(!screen_present(true, |_| false), "Linux with no session");
        assert!(screen_present(true, |name| name == "DISPLAY"));
        assert!(screen_present(true, |name| name == "WAYLAND_DISPLAY"));
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn the_address_is_one_argument() {
        let command = command("http://localhost:8467/?one=1&two=2");
        assert_eq!(command.get_program(), if cfg!(target_os = "macos") { "open" } else { "xdg-open" });
        assert_eq!(command.get_args().collect::<Vec<_>>(), ["http://localhost:8467/?one=1&two=2"]);
    }
}
