#!/usr/bin/env bash
# shellcheck disable=SC2015,SC2016  # "check && pass || bad": pass only prints; the stand-ins expand their own variables
# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
# The installers' one list of changes and one question (Tap #46): linux/install.sh and macos/install.sh from end to
# end, with nothing of this computer touched. (windows/install.ps1: install-list.ps1.)
#
# Each install runs with its own HOME and with a PATH that has only plain file tools and stand-ins: sudo, apt-get,
# setcap, systemctl, brew, launchctl … only write their arguments to a log. So the test shows, for each answer, what
# the installer ran and wrote: nothing before the answer or after "n", every line on Enter (chrony and SNMP too: user,
# 2026-12-17, "select all should be the default"), each line left out on its number or --without, every line on again
# on an update, and no wait without a terminal.
#
#   bash host/tests/install-list.sh
#   BASH_UNDER_TEST=/usr/local/bin/bash bash host/tests/install-list.sh   the installers on another bash (macOS has 3.2)
set -uo pipefail
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT
SH=${BASH_UNDER_TEST:-$(command -v bash)}
fail=0
pass() { echo "  ok  $1"; }
bad() { echo "  FAIL $1"; fail=1; sed 's/^/       | /' "$TMP/out" 2>/dev/null | tail -60; }
eq() { if [ "$2" = "$3" ]; then pass "$1"; else bad "$1: got [$2] want [$3]"; fi; }
ran() { if grep -qE -- "$2" "$CALLS"; then pass "$1"; else bad "$1: not run: $2"; fi; }
not_ran() { if grep -qE -- "$2" "$CALLS"; then bad "$1: ran $(grep -E -- "$2" "$CALLS" | head -1)"; else pass "$1"; fi; }
says() { if grep -qF -- "$2" "$TMP/out"; then pass "$1"; else bad "$1: no line [$2]"; fi; }

# --- the closed PATH --------------------------------------------------------------------------------------------------
B=$TMP/bin; CALLS=$TMP/calls.log; export CALLS
mkdir -p "$B"
for t in awk cat cp cut dirname basename false grep head id install ln ls mkdir mv paste perl python3 rm rmdir sed seq sort tail tr true uname; do
  p=$(command -v "$t") && ln -s "$p" "$B/$t"
done
ln -s "$SH" "$B/bash"
[ -x /bin/sh ] && ln -s /bin/sh "$B/sh"
stub() { printf '#!%s\necho "%s $*" >> "$CALLS"\n%s\n' "$SH" "$1" "${2:-}" > "$B/$1"; chmod +x "$B/$1"; }
# sudo runs nothing; it reads what is piped to it (the rule and the policy texts)
stub sudo 'case " $* " in *" sh -c "*) cat >/dev/null ;; esac; exit 0'
for t in apt-get setcap systemctl udevadm pw-loopback ufw brew launchctl xattr open xdg-open docker; do stub "$t"; done
stub curl 'exit 1'
stub sleep
stub ditto 'cp -R "$1" "$2"'
stub pactl 'exit 1'

# --- a download of each system ----------------------------------------------------------------------------------------
package() {  # package <linux|macos> <name> [site]
  local d="$TMP/$2"
  mkdir -p "$d"
  for f in "$ROOT/$1"/*; do [ -d "$f" ] || cp -L "$f" "$d/"; done
  for a in x86_64 arm64; do echo plugin > "$d/wbs-tap-obs-$a.so"; done
  for a in "" -x86_64 -arm64; do printf '#!/bin/sh\nexit 0\n' > "$d/ward-beck-audio-tap$a"; chmod +x "$d/ward-beck-audio-tap$a"; done
  [ "${3:-}" = site ] && { mkdir -p "$d/site"; echo xtm > "$d/site/index.html"; }
  return 0
}
package linux lin; package linux lin-site site
package macos mac; package macos mac-site site

H=$TMP/home
new_home() { rm -rf "$H"; mkdir -p "$H"; }
# run <package> <answers, or - for no terminal> [arguments]: the installer's output in $TMP/out, what it ran in $CALLS
run() {
  local pkg="$1" ans="$2"; shift 2
  : > "$CALLS"
  local -a e=(HOME="$H" PATH="$B" CALLS="$CALLS" TAP_FW=ufw USER=tester TAP_LIMITS="${TAP_LIMITS:-}")
  if [ "$ans" = - ]; then
    env -i "${e[@]}" "$SH" "$TMP/$pkg/install.sh" "$@" </dev/null >"$TMP/out" 2>&1
  else
    printf '%b' "$ans" | env -i "${e[@]}" WBS_INSTALL_TTY=1 "$SH" "$TMP/$pkg/install.sh" "$@" >"$TMP/out" 2>&1
  fi
  RC=$?
}
changed() { find "$H" -type f | wc -l | tr -d ' '; cat "$CALLS"; }
json() { sed -n "s/.*\"$1\": *\"\\{0,1\\}\\([a-z ]*\\).*/\\1/p" "$J" | head -1; }
line() { sed -n "s/^ \\[.\\] *\\([0-9]*\\)  $1 .*/\\1/p" "$TMP/out" | head -1; }  # the number of a line
mark() { sed -n "s/^ \\[\\(.\\)\\] *[0-9]*  $1 .*/\\1/p" "$TMP/out" | head -1; }  # x or a space

# --- Linux ------------------------------------------------------------------------------------------------------------
echo "Linux: nothing before the answer"
J=$H/.config/ward-beck-audio-tap/tap.json
new_home; run lin - --profile full
eq "new install, no terminal, no --yes: exit 2" "$RC" 2
eq "  nothing written, nothing run" "$(changed)" 0
says "  it says to give --yes" "give --yes"
run lin "" --profile full
eq "the input ends at the question: exit 2" "$RC" 2
eq "  nothing written, nothing run" "$(changed)" 0
run lin "n\n" --profile full
eq "n: exit 2" "$RC" 2
eq "  nothing written, nothing run" "$(changed)" 0
run lin - --profile full --without nonsense
eq "a name that is not on the list: exit 2, nothing run" "$RC $(changed)" "2 0"
# the question is one, after the profile menu
run lin "2\nn\n"
eq "the profile menu, then the one question" "$(grep -c 'Enter = go on' "$TMP/out")" 1
eq "  nothing written, nothing run" "$(changed)" 0

echo "Linux: Enter"
run lin "\n" --profile full
eq "installs" "$RC" 0
ran "GStreamer" "^sudo -n apt-get install -y gstreamer"
ran "chrony" "^sudo -n apt-get install -y chrony"
ran "the PTP right" "^sudo -n setcap"
ran "the Stream Deck rule or no rules folder here" "$([ -d /etc/udev/rules.d ] && echo '70-ward-beck-streamdeck' || echo setcap)"
ran "the browser policy" "/etc/opt/chrome/policies/managed"
ran "the firewall" "^sudo -n ufw allow .* 9010"
ran "SNMP's port" "ufw allow .* 161"
ran "the audio bridge" "enable xtm-audio-bridge"
eq "tap.json: SNMP, nothing left out" "$(json snmp)/$(json left_out)" "true/"
eq "  its line was marked" "$(mark snmp)" "x"
[ -x "$H/.local/bin/ward-beck-audio-tap" ] && pass "the Tap" || bad "no Tap"

echo "Linux: the firewall opens exactly the profile's rows of tap-ports.tsv (Tap #83)"
# What the table says, read here on its own: a profile opens its tier and the tiers below (listen < full < lab), snmp
# rows with full and lab when SNMP is on (it is with --yes). The Tap binds 0.0.0.0 from the same rows (cargo test -p
# wbs-common: each_control_port_binds_what_its_profile_opens), so what listens on every interface is what is opened.
table_rows() {  # table_rows <profile>: "proto port" a line, sorted
  awk -v p="$1" '$1 !~ /^#/ && NF >= 6 {
    t = $1; ok = 0
    if (t == "listen") ok = (p == "listen" || p == "full" || p == "lab")
    if (t == "full" || t == "snmp") ok = (p == "full" || p == "lab")
    if (t == "lab") ok = (p == "lab")
    if (ok) print $2, $3 }' "$ROOT/linux/tap-ports.tsv" | sort
}
ufw_opened() {  # what the installer opened, as "proto port", sorted
  sed -n 's/^sudo -n ufw allow proto \([a-z]*\) to \([^ ]*\) port \([0-9:]*\) .*/\1 \2 \3/p' "$CALLS" \
    | awk '{ port = $3; gsub(":", "-", port); print ($2 == "any" ? $1 : "rtp"), port }' | sort
}
for p in local listen full lab; do
  new_home; run lin - --profile "$p" --yes
  eq "$p: installs" "$RC" 0
  eq "$p: the ufw rules equal the table" "$(ufw_opened | paste -sd' ')" "$(table_rows "$p" | paste -sd' ')"
done
eq "full opens the control ports it announces on" "$(new_home; run lin - --profile full --yes; ufw_opened | grep -cE '^(tcp (9000|901[0-7])|udp 9017)$')" 10

echo "Linux: --yes"
new_home; run lin - --profile full --yes
eq "installs with no terminal" "$RC" 0
ran "GStreamer" "^sudo -n apt-get install -y gstreamer"
ran "chrony" "^sudo -n apt-get install -y chrony"
eq "SNMP" "$(json snmp)" true
for how in --snmp --with=snmp; do
  new_home; run lin - --profile full --yes "$how"
  eq "$how: SNMP" "$(json snmp)" true
  ran "  its port" "^sudo -n ufw allow .* 161"
done
run lin -
eq "an update with no terminal: SNMP stays on" "$(json snmp)" true
run lin - --yes
eq "an update with --yes: SNMP stays on" "$(json snmp)" true
run lin "\n"
eq "an update with Enter: SNMP stays on" "$(json snmp)" true
run lin "$(line snmp)\n"
eq "an update with its number: SNMP off" "$(json snmp)" false
printf '{"profile": "full"}\n' > "$J"; run lin - --yes
eq "an update of a tap.json with no SNMP in it: on" "$(json snmp)" true
new_home; run lin - --profile full --yes --without chrony
not_ran "--without chrony: no chrony" "chrony"
new_home; run lin - --profile full --yes --no-snmp
eq "--no-snmp: no SNMP" "$(json snmp)" false

echo "Linux: numbers"
new_home; run lin "n\n" --profile full
all="$(line gstreamer) $(line caps) $(line browsers) $(line firewall) $(line bridge) $(line udev)"
C=$(line chrony)
eq "chrony is the last line, and on" "$(mark chrony)/$C" "x/$(grep -cE '^ \[.\]' "$TMP/out")"
run lin "99\nabc\n$all $C $(line snmp)\n" --profile full
eq "a wrong number and a word are asked again; then it installs" "$RC" 0
not_ran "every line left out: no sudo at all" "^sudo"
not_ran "  no bridge" "enable xtm-audio-bridge"
for w in "GStreamer not installed" "chrony not installed" "PTP permission left out" "Browser policy left out" "Firewall (ufw) left as it is" "audio bridge left out" "SNMP not installed"; do says "  it says: $w" "$w"; done
[ -x "$H/.local/bin/ward-beck-audio-tap" ] && pass "  the Tap is installed" || bad "no Tap"
eq "  kept in tap.json" "$(json snmp)/$(json left_out | tr ' ' '\n' | grep -v '^udev$' | sort | tr '\n' ' ')" "false/bridge browsers caps firewall gstreamer "
new_home; run lin "$C\n" --profile full
not_ran "chrony's number leaves it out" "chrony"
ran "  the rest is done" "^sudo -n setcap"
run lin "n\n" --profile full; new_home; run lin "$(line snmp)\n" --profile full
eq "SNMP's number leaves it out" "$(json snmp)/$(json left_out)" "false/"

echo "Linux: an update starts with every line on again"
new_home; run lin "$(line firewall)\n" --profile full
run lin -
eq "no terminal, no --yes: it goes on" "$RC" 0
ran "  the firewall is on again" "ufw allow"
eq "  and SNMP" "$(json snmp)/$(json left_out)" "true/"
run lin - --yes --without firewall
not_ran "--without leaves it out" "ufw"
run lin - --yes
ran "  the next update puts it in again" "ufw allow"
rm -f "$B/pw-loopback"; printf '{"profile": "full", "snmp": true, "left_out": "bridge"}\n' > "$J"; run lin - --yes
eq "a choice for a line that is not on this list stays" "$(json left_out)" bridge
stub pw-loopback
printf '{"profile": "full", "snmp": false}\n' > "$J"; run lin -
eq "an install from before the list: SNMP on too" "$RC/$(json snmp)" "0/true"

echo "Linux: real-time priority (the group pipewire)"
GROUPS_NOW=$TMP/groups; echo tester > "$GROUPS_NOW"; export GROUPS_NOW
L=$TMP/limits; mkdir -p "$L/limits.d"
rm -f "$B/id"; ID=$(command -v id)
stub getent 'case "$2" in pipewire) echo "pipewire:x:118:"; exit 0 ;; esac; exit 2'
printf '#!%s\ncase "$1" in -un) echo tester ;; -nG) cat "%s" ;; *) exec "%s" "$@" ;; esac\n' "$SH" "$GROUPS_NOW" "$ID" > "$B/id"; chmod +x "$B/id"
export TAP_LIMITS=$L
new_home; run lin "n\n" --profile full
eq "the group gives no priority: no line" "$(line realtime)" ""
echo '#@pipewire - rtprio 95' > "$L/limits.d/25-pw-rlimits.conf"; run lin "n\n" --profile full
eq "the limit is commented out: no line" "$(line realtime)" ""
printf '# PipeWire\n@pipewire   - rtprio  95\n@pipewire   - nice    -19\n' > "$L/limits.d/25-pw-rlimits.conf"
run lin "n\n" --profile full
eq "the group gives it: the line, marked" "$(mark realtime)" x
says "  it names the group and the login" "adds you to the system group pipewire (sudo usermod -aG pipewire tester); it works after the next login"
not_ran "  nothing run before the answer" "usermod"
run lin "\n" --profile full
ran "Enter: added to the group" "^sudo -n usermod -aG pipewire tester"
says "  the end says to log in again" "Log out and log in again (or restart the computer)"
new_home; run lin "$(run lin "n\n" --profile full; line realtime)\n" --profile full
not_ran "its number leaves it out" "usermod"
says "  it says so" "Real-time priority left out"
grep -q "Log out and log in again" "$TMP/out" && bad "  and no login line" || pass "  and no login line"
run lin -
ran "  an update puts it in again (every line starts on)" "usermod"
new_home; echo "tester pipewire" > "$GROUPS_NOW"; run lin "\n" --profile full
eq "in the group already: no line, nothing run" "$(line realtime)$(grep -c usermod "$CALLS")" 0
rm -f "$B/getent"; echo tester > "$GROUPS_NOW"; run lin "\n" --profile full
eq "no such group: no line, nothing run" "$(line realtime)$(grep -c usermod "$CALLS")" 0
unset TAP_LIMITS; rm -f "$B/id"; ln -s "$ID" "$B/id"

echo "Linux: the XTM"
new_home; run lin-site "\n" --profile local
[ -f "$H/.local/share/ward-beck-audio-tap/site/index.html" ] && pass "Enter installs it" || bad "no site"
run lin -
[ -f "$H/.local/share/ward-beck-audio-tap/site/index.html" ] && pass "the plain download keeps it" || bad "site lost"
run lin-site "$(run lin-site "n\n"; line site)\n"
[ -e "$H/.local/share/ward-beck-audio-tap/site" ] && bad "the site is left" || pass "its number leaves it out"
run lin-site - --yes
[ -f "$H/.local/share/ward-beck-audio-tap/site/index.html" ] && pass "an update puts it in again" || bad "the update left it out"
run lin-site - --yes --no-site
[ -e "$H/.local/share/ward-beck-audio-tap/site" ] && bad "the site is left" || pass "--no-site leaves it out"
run lin-site - --yes --site
[ -f "$H/.local/share/ward-beck-audio-tap/site/index.html" ] && pass "--site puts it in" || bad "no site"

echo "Linux: the OBS plugin"
P=$H/.config/obs-studio/plugins/wbs-tap/bin/64bit/wbs-tap.so
new_home; run lin - --profile local --yes
grep -q "  obs  " "$TMP/out" && bad "no OBS: no line" || pass "no OBS: no line"
[ -e "$P" ] && bad "  and no plugin" || pass "  and no plugin"
run lin - --yes --with obs
[ -f "$P" ] && pass "--with obs: installed before OBS is there" || bad "no plugin"
new_home; mkdir -p "$H/.config/obs-studio"; run lin "\n" --profile local
[ -f "$P" ] && pass "OBS is here: Enter installs it" || bad "no plugin"
run lin "$(run lin "n\n"; line obs)\n"
[ -e "$P" ] && bad "the plugin is left" || pass "its number takes it away"
run lin - --yes
eq "  an update puts it in again" "$([ -e "$P" ] && echo there)/$(json left_out)" "there/"

# --- macOS ------------------------------------------------------------------------------------------------------------
echo "macOS"
J="$H/Library/Application Support/Ward-Beck Audio Tap/tap.json"
D="$H/Library/Application Support/Ward-Beck/Audio Tap"
new_home; run mac - --profile full
eq "new install, no terminal, no --yes: exit 2, nothing written or run" "$RC $(changed)" "2 0"
run mac "n\n" --profile full
eq "n: exit 2, nothing written or run" "$RC $(changed)" "2 0"
grep -q chrony "$TMP/out" && bad "a clock line" || pass "no clock service on the list"
run mac "\n" --profile full
eq "Enter installs" "$RC" 0
ran "GStreamer" "^brew install gstreamer"
ran "the firewall" "^sudo .*socketfilterfw --unblockapp"
ran "the browser policy" "^sudo defaults write"
ran "the LaunchAgent" "^launchctl bootstrap"
eq "tap.json" "$(json profile)/$(json snmp)/$(json left_out)/$(json test_mode)" "full/true//false"
new_home; run mac "n\n" --profile full
run mac "$(line gstreamer) $(line firewall) $(line browsers) $(line snmp)\n" --profile full
eq "every line left out: installs" "$RC" 0
not_ran "  no brew, no sudo" "^(brew|sudo)"
eq "  kept in tap.json" "$(json snmp)/$(json left_out)" "false/gstreamer firewall browsers"
[ -x "$D/ward-beck-audio-tap" ] && pass "  the Tap is installed" || bad "no Tap"
run mac -
eq "an update with no terminal goes on" "$RC" 0
ran "  every line on again" "^sudo .*socketfilterfw --unblockapp"
run mac - --yes --without firewall,browsers
not_ran "--without leaves them out" "socketfilterfw|defaults write"
new_home; run mac - --profile full --yes
eq "--yes: SNMP" "$(json snmp)" true
new_home; run mac - --profile full --yes --snmp
eq "--snmp: SNMP" "$(json snmp)" true
run mac -
eq "  an update keeps it" "$(json snmp)" true
new_home; run mac-site - --profile local --yes
[ -f "$D/site/index.html" ] && pass "--yes installs the XTM of the -site download" || bad "no site"
ran "local: the firewall blocks the Tap" "^sudo .*socketfilterfw --blockapp"
run mac-site - --no-site --yes
[ -e "$D/site" ] && bad "the site is left" || pass "--no-site removes it"

echo
if [ "$fail" = 0 ]; then echo "install-list: all passed"; else echo "install-list: FAILED"; fi
exit "$fail"
