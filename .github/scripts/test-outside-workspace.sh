#!/usr/bin/env bash
# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
# Runs the tests of every crate that `cargo test --workspace` does not reach (Tap #93): the module crates that
# Plugin-Core takes by git address, the spectrolith worker and utils/gpu.
# The list is derived, not kept by hand: each Cargo.toml under modules/, apps/ and utils/ whose workspace root is not
# this folder; each such workspace is tested once. A manifest that cargo cannot read fails the run. A submodule inside a
# module's clone is left out when the module's clone is
# here; modules/SUB MODULE - COMS.WBSps.ca/Microcom-Simulator is a workspace member, so `cargo test --workspace` tests it.
# utils/gpu takes Plugin-Core from the folder beside this one (../Ward-Beck-Plugin-Core).
# Usage: bash .github/scripts/test-outside-workspace.sh [--list]     (needs cargo and jq; exit 1 and what failed)
set -uo pipefail
cd "$(dirname "$0")/../.."
top=$(pwd -P)
# one build folder for all, so that a dependency is compiled once
build_folder="$top/target/outside-workspace"
tested=" " failed="" count=0
while read -r manifest; do
  case "$manifest" in
    modules/*/*/*) nested=${manifest#modules/*/}; [ ! -e "${manifest%/"$nested"}/${nested%%/*}/.git" ] || continue ;;
  esac
  if ! root=$(cargo metadata --no-deps --format-version 1 --manifest-path "$manifest" | jq -r .workspace_root) || [ -z "$root" ]; then
    failed="$failed $manifest"; continue
  fi
  [ "$root" = "$top" ] && continue
  case "$tested" in *" $root "*) continue ;; esac
  tested="$tested$root "; count=$((count + 1))
  echo "::group::cargo test ${manifest}"
  if [ "${1:-}" != --list ]; then cargo test --target-dir "$build_folder" --manifest-path "$manifest" || failed="$failed $manifest"; fi
  echo "::endgroup::"
done < <(find "SUB MODULE - core" "SUB MODULE - Generators" modules apps utils -name Cargo.toml -not -path '*/target/*' -not -path '*/node_modules/*' | sort)
echo "crates outside the workspace: $count"
[ "$count" -gt 0 ] || { echo "::error::no crate found outside the workspace: are the submodules here?"; exit 1; }
[ -z "$failed" ] || { echo "::error::crates whose tests fail:$failed"; exit 1; }
