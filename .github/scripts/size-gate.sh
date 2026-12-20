#!/usr/bin/env bash
# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
# The download size gate of a release (Ward-Beck-Audio-Tap#24).
#
# Why: a user downloads the Tap once in some months, sometimes on a slow hotel network. A download that grows with
# each release is a cost to that user, and nothing showed the growth. This script compares each archive with the
# same archive of the latest release and stops a release that grew more than 10 % without a reason.
#
# Reads:  ASSETS_DIR/*.tar.gz and ASSETS_DIR/*.zip (the archives of this run);
#         LAST_JSON, the output of `gh release view --json tagName,assets` for the latest release;
#         NOTE_FILE (optional), the message of the tag. A line that starts with "SIZE:" gives the reason for a growth.
# Writes: a table (asset, last, now, change) to stdout, and to $GITHUB_STEP_SUMMARY when that file is set.
# Exit:   1 with --enforce when an archive grew more than 10 % and the note has no SIZE: line; else 0.
#         An archive that the latest release does not have is shown as "new" and never fails the gate.
# Usage:  bash .github/scripts/size-gate.sh [--enforce] [--note NOTE_FILE] ASSETS_DIR LAST_JSON
# Needs:  jq, awk, `stat` (GNU or BSD).
set -euo pipefail

enforce=0
note=""
while [ $# -gt 0 ]; do
  case "$1" in
    --enforce) enforce=1; shift ;;
    --note) note="$2"; shift 2 ;;
    -h|--help) sed -n '3,16p' "$0"; exit 0 ;;
    *) break ;;
  esac
done
if [ $# -ne 2 ]; then
  echo "usage: $0 [--enforce] [--note NOTE_FILE] ASSETS_DIR LAST_JSON" >&2
  exit 2
fi
assets=$1
last_json=$2
limit=10

# The size of a file in bytes. Why: the GNU `stat` (Linux runners) and the BSD `stat` (a Mac) take different options.
size_of() { stat -c %s "$1" 2>/dev/null || stat -f %z "$1"; }

# 19119175 -> "19.1 MB". Why: the table is read by a person; megabytes with one decimal is the precision that matters.
megabytes() { awk -v bytes="$1" 'BEGIN { printf "%.1f MB", bytes / 1000000 }'; }

last_tag=$(jq -r '.tagName // "none"' "$last_json")
table="| Asset | Last ($last_tag) | Now | Change |
|---|---:|---:|---:|"
grew=""
shopt -s nullglob
for archive in "$assets"/*.tar.gz "$assets"/*.zip; do
  name=$(basename "$archive")
  now=$(size_of "$archive")
  last=$(jq -r --arg name "$name" '[.assets[]? | select(.name == $name) | .size][0] // empty' "$last_json")
  if [ -z "$last" ] || [ "$last" -eq 0 ]; then
    table+=$'\n'"| $name | - | $(megabytes "$now") | new |"
    continue
  fi
  change=$(awk -v now="$now" -v last="$last" 'BEGIN { printf "%+.1f %%", (now - last) * 100 / last }')
  # Integer test (now * 100 > last * 110). Why: no floating point in the shell, and awk prints only the text.
  if [ $((now * 100)) -gt $((last * (100 + limit))) ]; then
    change="$change (over $limit %)"
    grew+="$name "
  fi
  table+=$'\n'"| $name | $(megabytes "$last") | $(megabytes "$now") | $change |"
done

echo "$table"
if [ -n "${GITHUB_STEP_SUMMARY:-}" ]; then
  printf '## Download sizes\n\n%s\n' "$table" >> "$GITHUB_STEP_SUMMARY"
fi

if [ -z "$grew" ]; then
  echo "✔ no archive grew more than $limit % since $last_tag"
  exit 0
fi
reason=""
if [ -n "$note" ] && [ -f "$note" ]; then
  reason=$(grep -m1 -E '^[[:space:]]*SIZE:' "$note" || true)
fi
if [ -n "$reason" ]; then
  echo "✔ grew more than $limit %: ${grew% }; the tag says why: ${reason#"${reason%%[![:space:]]*}"}"
  exit 0
fi
if [ "$enforce" -eq 1 ]; then
  echo "✘ grew more than $limit % since $last_tag: ${grew% }. Find the cause, or add a line \"SIZE: <why>\" to the tag message."
  exit 1
fi
echo "! grew more than $limit % since $last_tag: ${grew% } (not a release tag: shown, not enforced)"
