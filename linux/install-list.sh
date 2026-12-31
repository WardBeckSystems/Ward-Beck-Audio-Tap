#!/usr/bin/env bash
# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
# The list of what an install will change, and its one question (Tap #46). Sourced by linux/install.sh and
# macos/install.sh (macos/install-list.sh is a link to this file).
#
# The installer adds its lines (list_always, list_add), asks one time (list_ask), then does only the lines that are
# on (list_on). Nothing is installed or written before list_ask gives 0.
# A terminal gets a menu (arrows, Space, Enter, q); a pipe or the tests get the printed list and its typed answer:
#   Enter           goes on with the lines as they are marked: all on (user, 2026-12-17: "select all should be the default")
#   "2 5"           changes those lines: one that is on is left out, one that is off goes in
#   n, or Control+C stops; nothing is changed
# --yes is Enter. With no terminal and no --yes, an update goes on as marked, and a new install stops with exit 2.
# Every line starts on, an update too: only --without NAME, or its number at the question, leaves one out. The names
# in LIST_BY_CHOICE are the exception: they start as the installer says, and go in only when a person chose them.
#
# macOS has bash 3.2: no associative arrays, and no "${array[@]}" of an empty array under set -u.
# Test hook: WBS_INSTALL_TTY=1 asks as if the standard input were a terminal.

LIST_COUNT=0
LIST_KEY=(); LIST_ON=(); LIST_TEXT=()
LIST_ALWAYS=""
LIST_WITH=" "; LIST_WITHOUT=" "   # the names of --with / --without
LIST_OLD=" "                      # the names that an earlier install left out (tap.json)
LIST_OWN=" snmp spectrolith motion "   # these keep their choice elsewhere (tap.json, a file), so they are not in "left_out"
LIST_BY_CHOICE=" motion "         # these start as list_add's second argument says

# Why: --with and --without take one name or several ("a,b"); a wrong name must stop the install, not be skipped.
# list_flag <with|without> <names> <every name this installer knows>
list_flag() {
  local name
  [ -n "$2" ] || { echo "✘ --$1 needs a name: $3" >&2; return 2; }
  for name in $(printf '%s' "$2" | tr ',' ' '); do
    case " $3 " in *" $name "*) ;; *) echo "✘ --$1 $name: not a line of the list ($3)" >&2; return 2 ;; esac
    # the last flag wins
    LIST_WITH="${LIST_WITH/ $name / }"; LIST_WITHOUT="${LIST_WITHOUT/ $name / }"
    if [ "$1" = with ]; then LIST_WITH="$LIST_WITH$name "; else LIST_WITHOUT="$LIST_WITHOUT$name "; fi
  done
}

# Why: an update keeps the choices made before. list_read <tap.json>
list_read() {
  [ -s "$1" ] || return 0
  LIST_OLD=" $(sed -n 's/.*"left_out": *"\([a-z ]*\)".*/\1/p' "$1" 2>/dev/null | head -1) "
}

# Why: the width is that of the terminal the list is shown on. A log or a pipe has none: one line each there, unless
# COLUMNS says otherwise. It is asked of /dev/tty, because the standard input may be a pipe or a here-string.
list_width() {
  local size="" width
  if [ -t 1 ]; then size=$({ stty size </dev/tty; } 2>/dev/null || true); fi   # "rows columns"
  width=${size##* }
  [ "${width:-0}" -gt 0 ] 2>/dev/null || width=${COLUMNS:-100000}
  LIST_WIDTH=$width
}

# Why: a long line breaks between words, and its next lines start under the text, not at the left edge.
# list_print <prefix> <text>, after list_width
list_print() {
  local room line="" word indent
  local measured=${1//•/-}   # one column for the dot in every locale: without UTF-8 bash counts its three bytes
  room=$((LIST_WIDTH - ${#measured} - 1))
  [ "$room" -ge 20 ] || room=20
  indent=$(printf '%*s' "${#measured}" '')
  local prefix="$1" words
  read -r -a words <<<"$2"
  for word in "${words[@]}"; do
    if [ -n "$line" ] && [ $((${#line} + 1 + ${#word})) -gt "$room" ]; then
      printf '%s%s\n' "$prefix" "$line"
      prefix="$indent"; line="$word"
    else
      line="${line:+$line }$word"
    fi
  done
  printf '%s%s\n' "$prefix" "$line"
}

# Why: what an install cannot do without is on the list too, with no number.
list_always() { LIST_ALWAYS="$LIST_ALWAYS$1"$'\n'; }

# Why: one line of the list. list_add <name> <yes|no: how it stands when nobody chose> <text>
list_add() {
  # every line starts on (user, 2026-12-17: "select all should be the default"); $2 counts only for LIST_BY_CHOICE
  local on=yes
  case "$LIST_BY_CHOICE" in *" $1 "*) on="$2" ;; esac
  case "$LIST_WITH" in *" $1 "*) on=yes ;; esac
  case "$LIST_WITHOUT" in *" $1 "*) on=no ;; esac
  LIST_KEY[LIST_COUNT]="$1"; LIST_ON[LIST_COUNT]="$on"; LIST_TEXT[LIST_COUNT]="$3"
  LIST_COUNT=$((LIST_COUNT + 1))
}

# Why: the installer asks this before each step. A name that is not on the list (already there, or not for this
# computer) is off.
list_on() {
  local line_index=0
  while [ "$line_index" -lt "$LIST_COUNT" ]; do
    if [ "${LIST_KEY[line_index]}" = "$1" ]; then [ "${LIST_ON[line_index]}" = yes ]; return; fi
    line_index=$((line_index + 1))
  done
  return 1
}

# Why: the clock service is not the Tap's own, so it stands apart from the rest of the list.
list_show() {
  local line_index=0 mark prefix always
  list_width
  echo "Nothing is installed or changed yet. This install will do these:"
  while IFS= read -r always; do
    [ -z "$always" ] || list_print "  •     " "$always"
  done <<<"$LIST_ALWAYS"
  while [ "$line_index" -lt "$LIST_COUNT" ]; do
    if [ "${LIST_KEY[line_index]}" = chrony ]; then
      echo "This computer's clock service:"
    fi
    if [ "${LIST_ON[line_index]}" = yes ]; then mark=x; else mark=" "; fi
    printf -v prefix ' [%s] %2d  %-11s ' "$mark" "$((line_index + 1))" "${LIST_KEY[line_index]}"
    list_print "$prefix" "${LIST_TEXT[line_index]}"
    line_index=$((line_index + 1))
  done
}

# Why: says what was not chosen, in the log of a script too.
list_summary() {
  local line_index=0 out=""
  while [ "$line_index" -lt "$LIST_COUNT" ]; do
    [ "${LIST_ON[line_index]}" = yes ] || out="$out ${LIST_KEY[line_index]}"
    line_index=$((line_index + 1))
  done
  if [ -n "$out" ]; then echo "Left out:$out"; else echo "Left out: nothing"; fi
}

# Why: the menu shows one short line for each step; the long text shows only for the line under the cursor.
list_label() {
  case "$1" in
    site) echo "Offline copy of the XTM web app" ;;
    gstreamer) echo "GStreamer packages" ;;
    caps) echo "PTP (Precision Time Protocol) permission" ;;
    realtime) echo "Real-time audio priority" ;;
    udev) echo "Stream Deck access" ;;
    browsers) echo "Browser policy for the Ward-Beck sites" ;;
    firewall) echo "Firewall rules" ;;
    bridge) echo "Computer sound as an XTM input" ;;
    obs) echo "OBS Studio plugin" ;;
    snmp) echo "SNMP (Simple Network Management Protocol)" ;;
    spectrolith) echo "Spectrolith meters" ;;
    nvidia) echo "NVIDIA NMOS controller" ;;
    chrony) echo "chrony replaces the clock service" ;;
    conditioning) echo "CONDITIONING in Docker (rights of root)" ;;
    motion) echo "FRAME RATE MOTION on the NVIDIA GPU" ;;
    *) echo "$1" ;;
  esac
}

# Why: draws the whole menu again after each key. list_draw <the line under the cursor>
list_draw() {
  local line_index=0 mark pointer style note
  list_width
  printf '\033[H\033[2J\n  \033[1mInstall the Ward-Beck Audio Tap\033[0m\n\n'
  while [ "$line_index" -lt "$LIST_COUNT" ]; do
    if [ "${LIST_ON[line_index]}" = yes ]; then mark=$'\033[32m[x]\033[0m'; else mark='[ ]'; fi
    pointer=' '; style=''
    if [ "$line_index" = "$1" ]; then pointer='>'; style=$'\033[7m'; fi
    note=""
    case "${LIST_TEXT[line_index]}" in *sudo*) note=$'  \033[2msudo\033[0m' ;; esac
    printf '  %s %s %s %-44s \033[0m%s\n' "$pointer" "$mark" "$style" "$(list_label "${LIST_KEY[line_index]}")" "$note"
    line_index=$((line_index + 1))
  done
  printf '\n  \033[1mEnter\033[0m install   \033[1mSpace\033[0m on / off   \033[1mArrows\033[0m move   \033[1mq\033[0m quit\n\n\033[2m'
  list_print "  " "${LIST_TEXT[$1]}"
  printf '\033[0m'
}

# Why: a checklist driven by single keys (user, 2026-12-25: the typed numbers were a poor screen). Control+C is read as
# a key, because people press it to copy: the first one only says so, a second one in a row stops.
# Exit status 0 = go on; 2 = stop.
list_menu() {
  local cursor=0 key saved interrupted=no status=0
  saved=$(stty -g)
  stty -echo -icanon -isig min 1 time 0
  printf '\033[?1049h\033[?25l'
  while :; do
    list_draw "$cursor"
    [ "$interrupted" = no ] || printf '\n  Copy is Control+Shift+C. Press Control+C again to quit.\n'
    # dd, not read -n: bash's read turns the Control+C signal on again. The x keeps the Enter key's newline.
    key=$(dd bs=8 count=1 2>/dev/null; printf x); key=${key%x}
    [ -n "$key" ] || { status=2; break; }   # the terminal is gone: never install
    if [ "$key" = $'\003' ]; then
      if [ "$interrupted" = yes ]; then status=2; break; fi
      interrupted=yes; continue
    fi
    interrupted=no
    case "$key" in
      $'\033[A'|$'\033OA') cursor=$(( (cursor + LIST_COUNT - 1) % LIST_COUNT )) ;;
      $'\033[B'|$'\033OB') cursor=$(( (cursor + 1) % LIST_COUNT )) ;;
      k) cursor=$(( (cursor + LIST_COUNT - 1) % LIST_COUNT )) ;;
      j) cursor=$(( (cursor + 1) % LIST_COUNT )) ;;
      ' ') if [ "${LIST_ON[cursor]}" = yes ]; then LIST_ON[cursor]=no; else LIST_ON[cursor]=yes; fi ;;
      $'\n'|$'\r') break ;;
      q|Q|n|N) status=2; break ;;
    esac
  done
  printf '\033[?25h\033[?1049l'
  stty "$saved"
  return "$status"
}

# Why: the one question. list_ask <--yes given: yes|no> <an update: yes|no>
# Exit status 0 = go on; 2 = stop, nothing changed.
list_ask() {
  local answer number numbers bad
  # a real terminal gets the menu; --yes, a pipe and the tests keep the printed list
  if [ "$1" != yes ] && [ "$LIST_COUNT" -gt 0 ] && [ -t 0 ] && [ -t 1 ] && [ "${TERM:-dumb}" != dumb ] && [ "${WBS_INSTALL_TTY:-}" != 1 ]; then
    list_menu || { echo "Stopped: nothing was installed"; return 2; }
    list_summary
    return 0
  fi
  list_show
  if [ "$LIST_COUNT" = 0 ]; then return 0; fi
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
    read -r answer || { echo; echo "✘ No answer: nothing was installed" >&2; return 2; }
    answer=$(printf '%s' "$answer" | tr ',' ' ')
    case "$answer" in
      [nNqQ]|[nN][oO]) echo "Stopped: nothing was installed"; return 2 ;;
      [yY]|[yY][eE][sS]) answer="" ;;
      *[!0-9\ ]*) echo "  Only the numbers of the list, please."; continue ;;
    esac
    bad=""; numbers=""
    for number in $answer; do
      number=$((10#$number))
      # a number typed two times counts one time
      case " $numbers " in *" $number "*) ;; *) numbers="$numbers $number" ;; esac
      if [ "$number" -lt 1 ] || [ "$number" -gt "$LIST_COUNT" ]; then bad="$number"; fi
    done
    [ -z "$bad" ] || { echo "  There is no line $bad (1 to $LIST_COUNT)."; continue; }
    for number in $numbers; do
      number=$((number - 1))
      if [ "${LIST_ON[number]}" = yes ]; then LIST_ON[number]=no; else LIST_ON[number]=yes; fi
    done
    list_summary
    return 0
  done
}

# Why: gives the names for "left_out" in tap.json: the lines that are off now, and the ones left out before that are
# not on this list (a download without the site, a package that is there already). The clock service is never in it:
# it is off every time.
list_left_out() {
  local line_index=0 out="$LIST_OLD" key
  while [ "$line_index" -lt "$LIST_COUNT" ]; do
    key="${LIST_KEY[line_index]}"
    out="${out/ $key / }"
    case "$LIST_OWN chrony " in
      *" $key "*) ;;
      *) [ "${LIST_ON[line_index]}" = yes ] || out="$out$key " ;;
    esac
    line_index=$((line_index + 1))
  done
  # shellcheck disable=SC2086  # split on purpose: one space between the names
  echo $out
}
