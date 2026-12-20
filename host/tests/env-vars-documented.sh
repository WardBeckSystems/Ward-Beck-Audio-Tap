#!/usr/bin/env bash
# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
# Every WBS_* environment variable that the Rust code names is in the table of docs/DEPLOYMENT.md.
#
# Why: the Tap is set by environment variables, and a variable that no page names is a setting nobody can find
# (Ward-Beck-Audio-Tap#15). The code names each one as a string literal ("WBS_PORT"), read by `std::env::var`, by a
# helper (`env_u`, list, `announce_with`) or by build.rs, so this test looks for the literals, not for one call.
# Reads: every *.rs file of the repository (submodules included, target/ left out) and docs/DEPLOYMENT.md.
# Usage: bash host/tests/env-vars-documented.sh   (exit 1 and the list of missing variables when one is missing)
set -euo pipefail
cd "$(dirname "$0")/../.."
documentation_page=docs/DEPLOYMENT.md
missing=$(
  grep -rhoE --include='*.rs' --exclude-dir=target --exclude-dir=.git '"WBS_[A-Z0-9_]+"' . \
    | tr -d '"' | sort -u \
    | while read -r variable_name; do grep -qE "^\| \`$variable_name\`" "$documentation_page" || echo "$variable_name"; done
)
count=$(grep -rhoE --include='*.rs' --exclude-dir=target --exclude-dir=.git '"WBS_[A-Z0-9_]+"' . | sort -u | wc -l)
if [ -n "$missing" ]; then
  echo "✘ WBS_* variables read in the code but not in the $documentation_page table:"
  while IFS= read -r line; do echo "  $line"; done <<< "$missing"
  exit 1
fi
echo "✔ all $count WBS_* variables of the code are in $documentation_page"
