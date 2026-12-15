#!/usr/bin/env bash
# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
# The system packages the Tap needs to build (libudev-dev: hidapi of the Stream Deck driver; pkg-config finds it).
# run.sh and install.sh source it on every start (user, 2026-12-14: "sudo apt install -y libudev-dev should be run
# every time the local application is run"). Installed: nothing to do, no password asked. Missing: sudo without a
# password, then sudo in a terminal, then pkexec (a password window) on the desktop; else it says the command.
# WBS_BUILD_CMD after wbs_build_missing: the command that installs what is missing; empty when nothing is.
# Why: install.sh puts the command on its list of changes before it installs anything.
wbs_build_missing() {
  local missing=() p
  WBS_BUILD_CMD=()
  if command -v dpkg >/dev/null; then
    for p in libudev-dev pkg-config; do dpkg -s "$p" >/dev/null 2>&1 || missing+=("$p"); done
    [ ${#missing[@]} -eq 0 ] && return 0
    WBS_BUILD_CMD=(apt-get install -y "${missing[@]}")
  elif command -v dnf >/dev/null; then
    pkg-config --exists libudev 2>/dev/null && return 0
    WBS_BUILD_CMD=(dnf install -y systemd-devel pkgconf-pkg-config)
  elif command -v pacman >/dev/null; then
    pkg-config --exists libudev 2>/dev/null && return 0
    WBS_BUILD_CMD=(pacman -S --noconfirm --needed systemd-libs pkgconf)
  fi
}
wbs_build_deps() {
  local cmd
  wbs_build_missing
  [ ${#WBS_BUILD_CMD[@]} -gt 0 ] || return 0
  cmd=("${WBS_BUILD_CMD[@]}")
  echo "• Build packages missing: installing (${cmd[*]})"
  if sudo -n "${cmd[@]}" >/dev/null 2>&1 || { [ -t 0 ] && sudo "${cmd[@]}"; } \
     || { [ -n "${DISPLAY:-}${WAYLAND_DISPLAY:-}" ] && command -v pkexec >/dev/null && pkexec "${cmd[@]}"; }; then
    echo "✔ Build packages installed"
  else
    echo "✘ Could not install them: run  sudo ${cmd[*]}" >&2
    return 1
  fi
}
