#!/usr/bin/env bash
# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
# The install choice for the Linux installer (Ward-Beck-Audio-Tap#84; sourced by install.sh and
# host/tests/install-modules.sh): which modules the Tap carries, "modules" in tap.json. The catalogue is
# tap-modules.tsv beside this file, the table the Tap reads too. A name is a module or a bucket, in any case; "all" is
# every module. A module that is not chosen is not started. Used by macos/install.sh too: bash 3.2 and the BSD
# (Berkeley Software Distribution) tools of macOS.

# An installed kit has the table beside this file; a source checkout has it in the submodule SUB MODULE - SUB MODULE - core/.
if [ -z "${TAP_MODULES:-}" ]; then
  TAP_MODULES=$(dirname "${BASH_SOURCE[0]}")/tap-modules.tsv
  [ -r "$TAP_MODULES" ] || TAP_MODULES=$(dirname "${BASH_SOURCE[0]}")/../SUB\ MODULE\ -\ SUB\ MODULE\ -\ core/linux/tap-modules.tsv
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

# Why: a choice saved before the footer renamed or split a bucket starts the same modules. tap_module_current <name>:
# the names that hold what an old name held (the "#was" lines of the table), else the name itself.
tap_module_current() {
  awk -F'\t' -v wanted="$1" '
    $1 == "#was" && tolower($2) == tolower(wanted) { found = $3; gsub(/,/, " ", found) }
    END { print found != "" ? found : wanted }' "$TAP_MODULES"
}

# Why: a wrong name must stop the install, not be skipped. Prints the name as the table writes it; status 2 if unknown.
# The rule of the Tap (utils/common/src/modules.rs): a name written as the table writes a bucket or a module is that
# one; in another case it is the bucket of that word, else the module.
tap_module_name() {
  awk -F'\t' -v wanted="$1" '
    BEGIN { lower = tolower(wanted) }
    /^#/ || NF < 2 { next }
    $2 != "CORE" && $2 == wanted { bucket = $2 }
    $1 != "-" && $1 == wanted { module = $1 }
    $2 != "CORE" && tolower($2) == lower { bucket_in_any_case = $2 }
    $1 != "-" && tolower($1) == lower { module_in_any_case = $1 }
    END {
      found = lower == "all" ? "all" : bucket != "" ? bucket : module != "" ? module : bucket_in_any_case != "" ? bucket_in_any_case : module_in_any_case
      if (found == "") exit 2
      print found
    }' "$TAP_MODULES"
}

# Why: --modules "a,b c" and the lines of --modules-file become the JSON (JavaScript Object Notation) array of
# tap.json: ["router","coms"]; "all" gives [] (every module). tap_modules_json <names>; status 2 and why on stderr.
tap_modules_json() {
  local name word canonical out="" everything=no
  set -f  # the names are words, never file patterns
  for name in ${1//,/ }; do
    for word in $(tap_module_current "$name"); do
      canonical=$(tap_module_name "$word") || { set +f; echo "✘ --modules $name: no module and no bucket. Buckets: $(tap_module_buckets | paste -sd' ' -)" >&2; return 2; }
      [ "$canonical" != all ] || everything=yes
      case ",$out," in *",\"$canonical\","*) ;; *) out="$out${out:+,}\"$canonical\"" ;; esac
    done
  done
  set +f
  [ -n "$out" ] || { echo "✘ --modules needs a name (a module, a bucket, or all)" >&2; return 2; }
  if [ "$everything" = yes ]; then echo "[]"; else echo "[$out]"; fi
}

# Why: the person sees what a pick brings, and the installer warns of an option whose module is left out.
# tap_modules_processes <JSON array of names>: one line "<module> <needed by, or ->" for each process of the choice, in
# the order of the table. "[]": every process.
tap_modules_processes() {
  awk -F'\t' -v asked="$1" '
    $1 == "#was" { was[tolower($2)] = $3; next }
    /^#/ || NF < 4 { next }
    { rows++; process[rows] = $1; bucket[rows] = $2; needs[rows] = $4; is_bucket[$2] = 1; is_process[$1] = 1
      bucket_word[tolower($2)] = 1 }
    END {
      gsub(/[^A-Za-z0-9_,-]/, "", asked)
      count = split(asked, saved, ",")
      for (position = 1; position <= count; position++) {
        old = tolower(saved[position])
        if (old == "all") count_all = 1
        names = names "," (old in was ? was[old] : saved[position])
      }
      name_count = split(names, name, ",")
      for (position = 1; position <= name_count; position++) {
        wanted = name[position]; lower = tolower(wanted)
        if (wanted == "") continue
        for (row = 1; row <= rows; row++) {
          if (wanted in is_bucket) picked = bucket[row] == wanted
          else if (wanted in is_process && wanted != "-") picked = process[row] == wanted
          else if (lower in bucket_word) picked = tolower(bucket[row]) == lower
          else picked = process[row] != "-" && tolower(process[row]) == lower
          if (picked && process[row] != "-") run[process[row]] = 1
        }
      }
      everything = count == 0 || count_all
      for (row = 1; row <= rows; row++)
        if (everything || bucket[row] == "CORE") run[process[row]] = 1
      for (identifier in run) queue[++tail] = identifier
      for (head = 1; head <= tail; head++)
        for (row = 1; row <= rows; row++) {
          if (process[row] != queue[head] || needs[row] == "-") continue
          need_count = split(needs[row], need, ",")
          for (position = 1; position <= need_count; position++)
            if (!(need[position] in run)) { run[need[position]] = 1; by[need[position]] = queue[head]; queue[++tail] = need[position] }
        }
      for (row = 1; row <= rows; row++)
        if (process[row] != "-" && (process[row] in run) && !shown[process[row]]++)
          print process[row], (process[row] in by ? by[process[row]] : "-")
    }' "$TAP_MODULES"
}

# Why: a pick brings what it needs; say which and why. tap_modules_needs <JSON array>: one line for each.
tap_modules_needs() {
  tap_modules_processes "$1" | awk '$2 != "-" { print "  also starts " $1 ", needed by " $2 }'
}

# Why: an option whose module is left out does nothing: say so. tap_modules_warn <JSON array> <option> <module>…
tap_modules_warn() {
  local choice="$1" option="$2" running module missing=""
  shift 2
  running=" $(tap_modules_processes "$choice" | awk '{ print $1 }' | tr '\n' ' ')"
  for module in "$@"; do
    case "$running" in *" $module "*) ;; *) missing="$missing $module" ;; esac
  done
  [ -z "$missing" ] || echo "⚠ $option needs the module(s)$missing, left out by your choice (add: --modules with them too)"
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
    printf 'Enter = every module, or numbers of the buckets and names of buckets or modules to keep (like: 5 7 router): ' >&2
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
