#!/usr/bin/env bash
# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
# The system packages the Tap needs to build (libudev-dev: hidapi of the Stream Deck driver; pkg-config finds it).
# run.sh and install.sh source it on every start (user, 2026-12-14: "sudo apt install -y libudev-dev should be run
# every time the local application is run"). Installed: nothing to do, no password asked. Missing: sudo without a
# password, then sudo in a terminal, then pkexec (a password window) on the desktop; else it says the command.
# WBS_BUILD_COMMAND after wbs_build_missing: the command that installs what is missing; empty when nothing is.
# Why: install.sh puts the command on its list of changes before it installs anything.
wbs_build_missing() {
  local missing=() package
  WBS_BUILD_COMMAND=()
  if command -v dpkg >/dev/null; then
    for package in libudev-dev pkg-config; do dpkg -s "$package" >/dev/null 2>&1 || missing+=("$package"); done
    [ ${#missing[@]} -eq 0 ] && return 0
    WBS_BUILD_COMMAND=(apt-get install -y "${missing[@]}")
  elif command -v dnf >/dev/null; then
    pkg-config --exists libudev 2>/dev/null && return 0
    WBS_BUILD_COMMAND=(dnf install -y systemd-devel pkgconf-pkg-config)
  elif command -v pacman >/dev/null; then
    pkg-config --exists libudev 2>/dev/null && return 0
    WBS_BUILD_COMMAND=(pacman -S --noconfirm --needed systemd-libs pkgconf)
  fi
}
wbs_build_dependencies() {
  local command_line
  wbs_build_missing
  [ ${#WBS_BUILD_COMMAND[@]} -gt 0 ] || return 0
  command_line=("${WBS_BUILD_COMMAND[@]}")
  echo "• Build packages missing: installing (${command_line[*]})"
  if sudo -n "${command_line[@]}" >/dev/null 2>&1 || { [ -t 0 ] && sudo "${command_line[@]}"; } \
     || { [ -n "${DISPLAY:-}${WAYLAND_DISPLAY:-}" ] && command -v pkexec >/dev/null && pkexec "${command_line[@]}"; }; then
    echo "✔ Build packages installed"
  else
    echo "✘ Could not install them: run  sudo ${command_line[*]}" >&2
    return 1
  fi
}
