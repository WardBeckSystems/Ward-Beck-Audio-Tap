#!/usr/bin/env bash
# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
#
# Build the official MXL (Media eXchange Layer) SDK (Software Development Kit; SUB MODULE - MXL-SDK = github.com/dmf-mxl/mxl, untouched) exactly as its
# docs/Building.md says: vcpkg + the Linux-Clang-Release preset. The library lands where the SDK's own
# Rust bindings look for it: SUB MODULE - MXL-SDK/build/Linux-Clang-Release/lib/libmxl.so.
#
# The Tap's MXL reader and writer (apps/mxl-sdk) load that library at run time, so the Tap builds and
# runs without it (the MXL side then says NO SDK). WBS_MXL_SO=<path> points the Tap at another libmxl.so.
#
# Usage:  linux/build-mxl-sdk.sh            (VCPKG_ROOT, or ~/.cache/wbs-vcpkg cloned + bootstrapped)
#         PRESET=Linux-GCC-Release linux/build-mxl-sdk.sh
set -euo pipefail
here="$(cd "$(dirname "$0")/.." && pwd)"
sdk="$here/SUB MODULE - MXL-SDK"
preset="${PRESET:-Linux-Clang-Release}"
[ -f "$sdk/CMakePresets.json" ] || git -C "$here" submodule update --init "SUB MODULE - MXL-SDK"

export VCPKG_ROOT="${VCPKG_ROOT:-$HOME/.cache/wbs-vcpkg}"
if [ ! -x "$VCPKG_ROOT/vcpkg" ]; then
  [ -d "$VCPKG_ROOT/.git" ] || git clone https://github.com/microsoft/vcpkg.git "$VCPKG_ROOT"
  "$VCPKG_ROOT/bootstrap-vcpkg.sh" -disableMetrics
fi

# The SDK's own build files do not take a path with a space, and its folder has some. So the build goes through a link
# whose path has none; it stays the same for this folder, because CMake keeps the path of its first run.
link="${XDG_CACHE_HOME:-$HOME/.cache}/wbs-mxl-sdk-$(printf %s "$sdk" | cksum | cut -d ' ' -f 1)"
mkdir -p "$(dirname "$link")"
ln -sfn "$sdk" "$link"
cd "$link"
# the library only: its tools and utilities need the GStreamer development packages (TOOLS=ON builds them too, mxl-info
# among them)
tools="${TOOLS:-OFF}"
# no clang-scan-deps (Ubuntu's clang-tools): the SDK uses no C++ modules, so CMake need not scan for them
scan=(); command -v clang-scan-deps >/dev/null || scan=(-DCMAKE_CXX_SCAN_FOR_MODULES=OFF)
cmake --preset "$preset" -DBUILD_TESTS=OFF -DBUILD_DOCS=OFF -DBUILD_TOOLS="$tools" -DBUILD_UTILS="$tools" "${scan[@]}"
cmake --build "build/$preset" --target all
ls -l "build/$preset/lib/"libmxl.so*
