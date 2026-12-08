#!/usr/bin/env bash
# Copyright (c) 2016 Tony Kuzub. All rights reserved. Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). Distribution and reuse, in part or in any form, is strictly frowned upon; usage and permissions: 1@like.audio
# Quick launcher for Ward-Beck Audio Tab: builds the release binary if needed, then runs it.
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"   # the repo root (the Rust workspace)
BIN="$HERE/target/release/ward-beck-audio-tab"
if [ ! -x "$BIN" ] || [ -n "$(find "$HERE/host" "$HERE/plugin" "$HERE/apps" "$HERE/utils" "$HERE/Cargo.toml" -newer "$BIN" -print -quit)" ]; then
    [ -f "$HERE/Generators/rust/Cargo.toml" ] && [ -f "$HERE/PTP/SRC/Cargo.toml" ] && [ -f "$HERE/Watermark/Cargo.toml" ] && [ -f "$HERE/modules/COMS.WBSps.ca/rust/Cargo.toml" ] || git -C "$HERE" submodule update --init Generators PTP Watermark modules
    cargo build --release --manifest-path "$HERE/Cargo.toml"
fi
exec "$BIN" "$@"
