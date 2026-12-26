#!/usr/bin/env bash
# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
# The install choice for the Linux installer (Ward-Beck-Audio-Tap#84; sourced by install.sh and
# host/tests/install-modules.sh): which modules the Tap carries, "modules" in tap.json. The catalogue is
# tap-modules.tsv beside this file, the table the Tap reads too. A name is a module or a bucket, in any case; "all" is
# every module. A module that is not chosen is not started.

# An installed kit has the table beside this file; a source checkout has it in the submodule core/.
if [ -z "${TAP_MODULES:-}" ]; then
  TAP_MODULES=$(dirname "${BASH_SOURCE[0]}")/tap-modules.tsv
  [ -r "$TAP_MODULES" ] || TAP_MODULES=$(dirname "${BASH_SOURCE[0]}")/../core/linux/tap-modules.tsv
fi

# Why: the buckets a person chooses from: every bucket but CORE (always runs), in the order of the table.
tap_module_buckets() {
  awk -F'\t' '!/^#/ && NF >= 2 && $2 != "CORE" && !seen[$2]++ { print $2 }' "$TAP_MODULES"
}

# Why: the modules of one bucket, for the menu. tap_modules_of <bucket>: one line, "-" rows (no process) left out.
tap_modules_of() {
  awk -F'\t' -v bucket="$1" '!/^#/ && $2 == bucket && $1 != "-" && !seen[$1]++ { out = out (out ? " " : "") $1 } END { print out }' "$TAP_MODULES"
}

# Why: the menu shows what a bucket costs. tap_modules_megabytes <bucket>: the measured resident memory of its
# processes (tap-modules-cost.tsv beside the catalogue), 0 with no file.
tap_modules_megabytes() {
  local costs="${TAP_MODULES%.tsv}-cost.tsv"
  [ -r "$costs" ] || { echo 0; return 0; }
  awk -F'\t' -v bucket="$1" '
    NR == FNR { if ($0 !~ /^#/) megabytes[$1] = $4; next }
    !/^#/ && $2 == bucket && !seen[$1]++ { total += megabytes[$1] }
    END { printf "%.0f\n", total }' "$costs" "$TAP_MODULES"
}

# Why: a wrong name must stop the install, not be skipped. Prints the name as the table writes it; status 2 if unknown.
tap_module_name() {
  awk -F'\t' -v wanted="$1" '
    BEGIN { wanted = tolower(wanted); if (wanted == "all") { found = "all" } }
    /^#/ || NF < 2 { next }
    found == "" && $2 != "CORE" && tolower($2) == wanted { found = $2 }
    found == "" && $1 != "-" && tolower($1) == wanted { found = $1 }
    END { if (found == "") exit 2; print found }' "$TAP_MODULES"
}

# Why: --modules "a,b c" and the lines of --modules-file become the JSON (JavaScript Object Notation) array of
# tap.json: ["ROUTER","coms"]; "all" gives [] (every module). tap_modules_json <names>; status 2 and why on stderr.
tap_modules_json() {
  local name canonical out="" everything=no
  set -f  # the names are words, never file patterns
  # PROCESSING, a bucket before 2026-12-25, is the two buckets it became
  for name in $(printf '%s' "${1//,/ }" | sed 's/\bprocessing\b/FILTERS DYNAMICS/Ig'); do
    canonical=$(tap_module_name "$name") || { set +f; echo "✘ --modules $name: no module and no bucket. Buckets: $(tap_module_buckets | paste -sd' ' -)" >&2; return 2; }
    [ "$canonical" != all ] || everything=yes
    case ",$out," in *",\"$canonical\","*) ;; *) out="$out${out:+,}\"$canonical\"" ;; esac
  done
  set +f
  [ -n "$out" ] || { echo "✘ --modules needs a name (a module, a bucket, or all)" >&2; return 2; }
  if [ "$everything" = yes ]; then echo "[]"; else echo "[$out]"; fi
}

# Why: --modules-file FILE: the names of a script's own list, one or more a line, "#" starts a comment.
tap_modules_file() {
  [ -r "$1" ] || { echo "✘ --modules-file $1: cannot be read" >&2; return 2; }
  sed 's/#.*//' "$1" | tr '\n' ' '
}

# Why: an upgrade keeps the choice; the installer compares it with a new one. Prints the array in tap.json as
# tap_modules_json writes it, [] when there is none.
tap_modules_read() {
  local names=""
  if [ -s "$1" ]; then
    names=$(tr '\n' ' ' < "$1" | sed -n 's/.*"modules": *\[\([^]]*\)\].*/\1/p' | tr -d ' ' || true)
  fi
  echo "[$names]"
}

# Why: a new install on a terminal picks the buckets after the list of changes; Enter is every module.
# Prints the JSON array. A number or a name from the list; the question comes again for a wrong one.
tap_modules_ask() {
  local answer word names number bucket
  local -a buckets=()
  while IFS= read -r bucket; do buckets+=("$bucket"); done < <(tap_module_buckets)
  {
    echo "Modules: what is not picked is not started. The core (engine, patchbay, parameters, tallies) always runs."
    for number in "${!buckets[@]}"; do
      printf ' %2d  %-13s %4s MB  %s\n' "$((number + 1))" "${buckets[number]}" "$(tap_modules_megabytes "${buckets[number]}")" "$(tap_modules_of "${buckets[number]}")"
    done
  } >&2
  while :; do
    printf 'Enter = every module, or numbers / names of the buckets to keep (like: 5 7): ' >&2
    read -r answer || { echo >&2; echo "[]"; return 0; }
    names=""
    set -f
    for word in ${answer//,/ }; do
      case "$word" in
        *[!0-9]*) names="$names $word" ;;
        *) number=$((10#$word))
           if [ "$number" -ge 1 ] && [ "$number" -le "${#buckets[@]}" ]; then names="$names ${buckets[number - 1]}"; else names="$names $word"; fi ;;
      esac
    done
    set +f
    [ -n "${names// /}" ] || { echo "[]"; return 0; }
    tap_modules_json "$names" && return 0
  done
}
