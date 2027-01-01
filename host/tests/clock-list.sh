#!/usr/bin/env bash
# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
# The root job of the clock list (linux/clock-list/wbs-clock-list, XTM (Ward-Beck XTM console) issue WardBeckSystems/XTM.WBSps.ca#447, Part 2)
# with a pretend chronyc: nothing of this computer is touched, and the time service of this computer is never asked.
#
# The pretend chronyc answers `-c sources` with a fixed list and writes each other call to a log. The test reads the
# log: which source got `prefer`, which got `noselect`, that `reselect` came last, and that a words file with any
# line that is not one of the fixed words changes nothing.
#
# Usage: host/tests/clock-list.sh     Exit 1 on any fault.
set -u
here="$(cd "$(dirname "$0")/../.." && pwd)"
job="$here/linux/clock-list/wbs-clock-list"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
faults=0
log="$work/chronyc.log"
cat > "$work/chronyc" <<'PRETEND'
#!/bin/sh
if [ "$1" = "-c" ] && [ "$2" = "sources" ]; then
  [ -f "$CHRONYC_DOWN" ] && exit 1
  printf '%s\n' '#,*,PHC0,0,4,377,13,0.0,0.0,0.0' '^,+,132.246.11.229,2,6,377,35,0.0,0.0,0.0' '^,?,time.example.net,0,10,0,-,0.0,0.0,0.0' '^,?,bad;name,0,10,0,-,0.0,0.0,0.0'
  exit 0
fi
echo "$*" >> "$CHRONYC_LOG"
PRETEND
chmod +x "$work/chronyc"
export CHRONYC="$work/chronyc" CHRONYC_LOG="$log" CHRONYC_DOWN="$work/down" WBS_CLOCK_LIST_READY="$work/run/ready"

check() { # check NAME WANTED: the log is WANTED
  if [ "$(cat "$log" 2>/dev/null)" = "$2" ]; then echo "ok   $1"; else echo "FAIL $1"; echo "--- wanted"; echo "$2"; echo "--- got"; cat "$log" 2>/dev/null; faults=$((faults + 1)); fi
  rm -f "$log"
}
run() { printf '%b' "$1" > "$work/words"; "$job" "$work/words" 2> "$work/errors"; }

run 'first ptp\n'
check "first ptp: the reference clock is preferred, nothing is held" "selectopts PHC0 -noselect +prefer
selectopts 132.246.11.229 -noselect -prefer
selectopts time.example.net -noselect -prefer
reselect"
[ -f "$work/run/ready" ] && echo "ok   the ready file tells the Tap that the list is in control" || { echo "FAIL no ready file"; faults=$((faults + 1)); }

run 'first ptp\nhold ptp\n'
check "PTP was lost: it is held, and chrony takes the next" "selectopts PHC0 +noselect -prefer
selectopts 132.246.11.229 -noselect -prefer
selectopts time.example.net -noselect -prefer
reselect"

run 'first network_time\nhold ptp\nhold network_time\n'
check "all lost: both are held, so chrony runs free until RETURN" "selectopts PHC0 +noselect -prefer
selectopts 132.246.11.229 +noselect -prefer
selectopts time.example.net +noselect -prefer
reselect"

run 'first network_time\n'
check "first network time: the servers are preferred" "selectopts PHC0 -noselect -prefer
selectopts 132.246.11.229 -noselect +prefer
selectopts time.example.net -noselect +prefer
reselect"

run ''
check "an empty file: chrony chooses by itself" "selectopts PHC0 -noselect -prefer
selectopts 132.246.11.229 -noselect -prefer
selectopts time.example.net -noselect -prefer
reselect"

for bad in 'first internal\n' 'first ptp\nhold ptp; rm -rf /\n' 'prefer PHC0\n' 'first  ptp\n' 'FIRST ptp\n' 'first ptp extra\n'; do
  run "$bad"
  code=$?
  if [ "$code" = 2 ] && [ ! -f "$log" ]; then echo "ok   refused whole: $(printf '%b' "$bad" | tr '\n' '|')"; else echo "FAIL not refused: $bad (exit $code)"; faults=$((faults + 1)); rm -f "$log"; fi
done

: > "$work/down"
run 'first ptp\n'
code=$?
if [ "$code" = 1 ] && [ ! -f "$log" ]; then echo "ok   chrony does not answer: nothing is set"; else echo "FAIL chrony down (exit $code)"; faults=$((faults + 1)); fi

[ "$faults" = 0 ] && echo "clock-list: all passed" || { echo "clock-list: $faults fault(s)"; exit 1; }
