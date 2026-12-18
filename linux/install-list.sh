#!/usr/bin/env bash
# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
# The list of what an install will change, and its one question (Tap #46). Sourced by linux/install.sh and
# macos/install.sh (macos/install-list.sh is a link to this file); windows/install.ps1 has the same in PowerShell.
#
# The installer adds its lines (list_always, list_add), asks one time (list_ask), then does only the lines that are
# on (list_on). Nothing is installed or written before list_ask gives 0.
#   Enter           goes on with the lines as they are marked: all on (user, 2026-12-17: "select all should be the default")
#   "2 5"           changes those lines: one that is on is left out, one that is off goes in
#   n, or Ctrl+C    stops; nothing is changed
# --yes is Enter. With no terminal and no --yes, an update goes on as marked, and a new install stops with exit 2.
# Every line starts on, an update too: only --without NAME, or its number at the question, leaves one out.
#
# macOS has bash 3.2: no associative arrays, and no "${array[@]}" of an empty array under set -u.
# Test hook: WBS_INSTALL_TTY=1 asks as if stdin were a terminal.

LIST_N=0
LIST_KEY=(); LIST_ON=(); LIST_TEXT=()
LIST_ALWAYS=""
LIST_WITH=" "; LIST_WITHOUT=" "   # the names of --with / --without
LIST_OLD=" "                      # the names that an earlier install left out (tap.json)
LIST_OWN=" snmp spectrolith "     # these have their own key in tap.json, so they are not in "left_out"

# Why: --with and --without take one name or several ("a,b"); a wrong name must stop the install, not be skipped.
# list_flag <with|without> <names> <every name this installer knows>
list_flag() {
  local n
  [ -n "$2" ] || { echo "✘ --$1 needs a name: $3" >&2; return 2; }
  for n in $(printf '%s' "$2" | tr ',' ' '); do
    case " $3 " in *" $n "*) ;; *) echo "✘ --$1 $n: not a line of the list ($3)" >&2; return 2 ;; esac
    # the last flag wins
    LIST_WITH="${LIST_WITH/ $n / }"; LIST_WITHOUT="${LIST_WITHOUT/ $n / }"
    if [ "$1" = with ]; then LIST_WITH="$LIST_WITH$n "; else LIST_WITHOUT="$LIST_WITHOUT$n "; fi
  done
}

# Why: an update keeps the choices made before. list_read <tap.json>
list_read() {
  [ -s "$1" ] || return 0
  LIST_OLD=" $(sed -n 's/.*"left_out": *"\([a-z ]*\)".*/\1/p' "$1" 2>/dev/null | head -1) "
}

# Why: what an install cannot do without is on the list too, with no number.
list_always() { LIST_ALWAYS="$LIST_ALWAYS  •     $1"$'\n'; }

# Why: one line of the list. list_add <name> <yes|no: how it stands when nobody chose> <text>
list_add() {
  # every line starts on (user, 2026-12-17: "select all should be the default"); $2 is kept for the callers
  local on=yes
  case "$LIST_WITH" in *" $1 "*) on=yes ;; esac
  case "$LIST_WITHOUT" in *" $1 "*) on=no ;; esac
  LIST_KEY[LIST_N]="$1"; LIST_ON[LIST_N]="$on"; LIST_TEXT[LIST_N]="$3"
  LIST_N=$((LIST_N + 1))
}

# Why: the installer asks this before each step. A name that is not on the list (already there, or not for this
# computer) is off.
list_on() {
  local i=0
  while [ "$i" -lt "$LIST_N" ]; do
    if [ "${LIST_KEY[i]}" = "$1" ]; then [ "${LIST_ON[i]}" = yes ]; return; fi
    i=$((i + 1))
  done
  return 1
}

# Why: the clock service is not the Tap's own, so it stands apart from the rest of the list.
list_show() {
  local i=0 mark
  echo "Nothing is installed or changed yet. This install will do these:"
  printf '%s' "$LIST_ALWAYS"
  while [ "$i" -lt "$LIST_N" ]; do
    if [ "${LIST_KEY[i]}" = chrony ]; then
      echo "This computer's clock service:"
    fi
    if [ "${LIST_ON[i]}" = yes ]; then mark=x; else mark=" "; fi
    printf ' [%s] %2d  %-11s %s\n' "$mark" "$((i + 1))" "${LIST_KEY[i]}" "${LIST_TEXT[i]}"
    i=$((i + 1))
  done
}

# Why: says what was not chosen, in the log of a script too.
list_summary() {
  local i=0 out=""
  while [ "$i" -lt "$LIST_N" ]; do
    [ "${LIST_ON[i]}" = yes ] || out="$out ${LIST_KEY[i]}"
    i=$((i + 1))
  done
  if [ -n "$out" ]; then echo "Left out:$out"; else echo "Left out: nothing"; fi
}

# Why: the one question. list_ask <--yes given: yes|no> <an update: yes|no>
# Exit status 0 = go on; 2 = stop, nothing changed.
list_ask() {
  local ans n nums bad
  list_show
  if [ "$LIST_N" = 0 ]; then return 0; fi
  if [ "$1" = yes ]; then echo "--yes: going on as marked"; list_summary; return 0; fi
  if [ ! -t 0 ] && [ "${WBS_INSTALL_TTY:-}" != 1 ]; then
    if [ "$2" = yes ]; then
      echo "Update with no terminal to ask: going on as marked"; list_summary; return 0
    fi
    echo "✘ New install and no terminal to ask: give --yes to accept the list (--without NAME leaves a line out, --with NAME puts one in). Nothing was installed." >&2
    return 2
  fi
  echo "[x] = will be done. A number changes its line: [x] is left out, [ ] goes in."
  while :; do
    printf 'Enter = go on as marked, numbers (like: 2 5) = change those lines and go on, n = stop: '
    read -r ans || { echo; echo "✘ No answer: nothing was installed" >&2; return 2; }
    ans=$(printf '%s' "$ans" | tr ',' ' ')
    case "$ans" in
      [nNqQ]|[nN][oO]) echo "Stopped: nothing was installed"; return 2 ;;
      [yY]|[yY][eE][sS]) ans="" ;;
      *[!0-9\ ]*) echo "  Only the numbers of the list, please."; continue ;;
    esac
    bad=""; nums=""
    for n in $ans; do
      n=$((10#$n))
      # a number typed two times counts one time
      case " $nums " in *" $n "*) ;; *) nums="$nums $n" ;; esac
      if [ "$n" -lt 1 ] || [ "$n" -gt "$LIST_N" ]; then bad="$n"; fi
    done
    [ -z "$bad" ] || { echo "  There is no line $bad (1 to $LIST_N)."; continue; }
    for n in $nums; do
      n=$((n - 1))
      if [ "${LIST_ON[n]}" = yes ]; then LIST_ON[n]=no; else LIST_ON[n]=yes; fi
    done
    list_summary
    return 0
  done
}

# Why: gives the names for "left_out" in tap.json: the lines that are off now, and the ones left out before that are
# not on this list (a download without the site, a package that is there already). The clock service is never in it:
# it is off every time.
list_left_out() {
  local i=0 out="$LIST_OLD" k
  while [ "$i" -lt "$LIST_N" ]; do
    k="${LIST_KEY[i]}"
    out="${out/ $k / }"
    case "$LIST_OWN chrony " in
      *" $k "*) ;;
      *) [ "${LIST_ON[i]}" = yes ] || out="$out$k " ;;
    esac
    i=$((i + 1))
  done
  # shellcheck disable=SC2086  # split on purpose: one space between the names
  echo $out
}
