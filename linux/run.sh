#!/usr/bin/env bash
# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
# Quick launcher for Ward-Beck Audio Tap: builds the release binary if needed, then runs it.
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"   # the repository root (the Rust workspace)
BIN="$HERE/target/release/ward-beck-audio-tap"
# its build packages (libudev-dev), checked every start; installed only when missing
# shellcheck source-path=SCRIPTDIR
# shellcheck source=build-deps.sh
. "$HERE/linux/build-deps.sh"
wbs_build_dependencies || true
if [ ! -x "$BIN" ] || [ -n "$(find "$HERE/host" "$HERE/core" "$HERE/apps" "$HERE/utils" "$HERE/Cargo.toml" -newer "$BIN" -print -quit)" ]; then
    if ! { [ -f "$HERE/SUB MODULE - SUB MODULE - core/Cargo.toml" ] && [ -f "$HERE/SUB MODULE - SUB MODULE - Generators/rust/Cargo.toml" ] && [ -f "$HERE/SUB MODULE - SUB MODULE - PTP/SRC/Cargo.toml" ] && [ -f "$HERE/SUB MODULE - SUB MODULE - Watermark/Cargo.toml" ] && [ -f "$HERE/modules/SUB MODULE - COMS.WBSps.ca/SUB MODULE - Microcom-Simulator/rust/Cargo.toml" ]; }; then
      git -C "$HERE" submodule update --init "SUB MODULE - core" "SUB MODULE - Generators" "SUB MODULE - PTP" "SUB MODULE - Watermark" modules
      git -C "$HERE" submodule update --init --recursive "modules/SUB MODULE - COMS.WBSps.ca"
    fi
    cargo build --release --manifest-path "$HERE/Cargo.toml"
fi
exec "$BIN" "$@"
