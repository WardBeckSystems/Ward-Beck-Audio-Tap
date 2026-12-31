#!/usr/bin/env bash
# shellcheck disable=SC2015,SC2016  # "check && pass || bad": pass only prints; the stand-ins expand their own variables
# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
# The installers' one list of changes and one question (Tap #46): linux/install.sh and macos/install.sh from end to
# end, with nothing of this computer touched. (The DOS release for Windows has no installer: dos/WARD-BECK-TAP.bat.)
#
# Each install runs with its own HOME and with a PATH that has only plain file tools and stand-ins: sudo, apt-get,
# setcap, systemctl, brew, launchctl … only write their arguments to a log. So the test shows, for each answer, what
# the installer ran and wrote: nothing before the answer or after "n", every line on Enter (chrony and SNMP (Simple
# Network Management Protocol) too: user,
# 2026-12-17, "select all should be the default"), each line left out on its number or --without, every line on again
# on an update, and no wait without a terminal.
#
#   bash host/tests/install-list.sh
#   BASH_UNDER_TEST=/usr/local/bin/bash bash host/tests/install-list.sh   the installers on another bash (macOS has 3.2)
set -uo pipefail
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
TEMPORARY_FOLDER=$(mktemp -d)
trap 'rm -rf "$TEMPORARY_FOLDER"' EXIT
BASH_PROGRAM=${BASH_UNDER_TEST:-$(command -v bash)}
fail=0
pass() { echo "  ok  $1"; }
bad() { echo "  FAIL $1"; fail=1; sed 's/^/       | /' "$TEMPORARY_FOLDER/out" 2>/dev/null | tail -60; }
eq() { if [ "$2" = "$3" ]; then pass "$1"; else bad "$1: got [$2] want [$3]"; fi; }
ran() { if grep -qE -- "$2" "$CALLS"; then pass "$1"; else bad "$1: not run: $2"; fi; }
not_ran() { if grep -qE -- "$2" "$CALLS"; then bad "$1: ran $(grep -E -- "$2" "$CALLS" | head -1)"; else pass "$1"; fi; }
says() { if grep -qF -- "$2" "$TEMPORARY_FOLDER/out"; then pass "$1"; else bad "$1: no line [$2]"; fi; }

# --- the closed PATH --------------------------------------------------------------------------------------------------
STAND_IN_FOLDER=$TEMPORARY_FOLDER/bin; CALLS=$TEMPORARY_FOLDER/calls.log; export CALLS
mkdir -p "$STAND_IN_FOLDER"
for tool in awk cat chmod cp cut dirname basename false grep head id install ln ls mkdir mv paste perl python3 rm rmdir sed seq sort tail tr true uname; do
  tool_path=$(command -v "$tool") && ln -s "$tool_path" "$STAND_IN_FOLDER/$tool"
done
ln -s "$BASH_PROGRAM" "$STAND_IN_FOLDER/bash"
[ -x /bin/sh ] && ln -s /bin/sh "$STAND_IN_FOLDER/sh"
stub() { printf '#!%s\necho "%s $*" >> "$CALLS"\n%s\n' "$BASH_PROGRAM" "$1" "${2:-}" > "$STAND_IN_FOLDER/$1"; chmod +x "$STAND_IN_FOLDER/$1"; }
# sudo runs nothing; it reads what is piped to it (the rule and the policy texts)
stub sudo 'case " $* " in *" sh -c "*) cat >> "$CALLS.piped" ;; esac; exit 0'
for tool in apt-get setcap systemctl udevadm pw-loopback ufw brew launchctl xattr open xdg-open; do stub "$tool"; done
# no Docker Compose here: the CONDITIONING tests put their own stand-in in
no_docker() { printf '#!%s\nexit 1\n' "$BASH_PROGRAM" > "$STAND_IN_FOLDER/docker"; chmod +x "$STAND_IN_FOLDER/docker"; }
no_docker
stub curl 'exit 1'
stub sleep
stub ditto 'cp -R "$1" "$2"'
stub pactl 'exit 1'

# --- a download of each system ----------------------------------------------------------------------------------------
package() {  # package <linux|macos> <name> [site]
  local download_folder="$TEMPORARY_FOLDER/$2"
  mkdir -p "$download_folder"
  for file in "$ROOT/$1"/*; do [ -d "$file" ] || cp -L "$file" "$download_folder/"; done
  [ "$1" != linux ] || cp -R "$ROOT/linux/conditioning" "$download_folder/"
  # the Linux package holds the tables of the submodule SUB MODULE - core/ beside its scripts (release.yml)
  [ "$1" != linux ] || cp -L "$ROOT/SUB MODULE - core/linux"/*.tsv "$download_folder/"
  for architecture in x86_64 arm64; do echo plugin > "$download_folder/wbs-tap-obs-$architecture.so"; done
  for suffix in "" -x86_64 -arm64; do printf '#!/bin/sh\nexit 0\n' > "$download_folder/ward-beck-audio-tap$suffix"; chmod +x "$download_folder/ward-beck-audio-tap$suffix"; done
  [ "$1" != macos ] || cp "$ROOT/linux/tap-modules.sh" "$ROOT/SUB MODULE - core/linux/tap-modules.tsv" "$ROOT/SUB MODULE - core/linux/tap-modules-cost.tsv" "$download_folder/"
  [ "${3:-}" = site ] && { mkdir -p "$download_folder/site"; echo xtm > "$download_folder/site/index.html"; }
  return 0
}
package linux lin; package linux lin-site site
package macos mac; package macos mac-site site

TEST_HOME=$TEMPORARY_FOLDER/home
new_home() { rm -rf "$TEST_HOME"; mkdir -p "$TEST_HOME"; }
# run <package> <answers, or - for no terminal> [arguments]: the installer's output in $TEMPORARY_FOLDER/out, what it ran in $CALLS
run() {
  local package_name="$1" answers="$2"; shift 2
  : > "$CALLS"; : > "$CALLS.piped"
  local -a environment=(HOME="$TEST_HOME" PATH="$STAND_IN_FOLDER" CALLS="$CALLS" TAP_FW=ufw USER=tester TAP_LIMITS="${TAP_LIMITS:-}" TAP_MXL_DOMAINS="$TEMPORARY_FOLDER/mxl" TAP_TMPFILES="$TEMPORARY_FOLDER/tmpfiles")
  if [ "$answers" = - ]; then
    env -i "${environment[@]}" "$BASH_PROGRAM" "$TEMPORARY_FOLDER/$package_name/install.sh" "$@" </dev/null >"$TEMPORARY_FOLDER/out" 2>&1
  else
    printf '%b' "$answers" | env -i "${environment[@]}" WBS_INSTALL_TTY=1 "$BASH_PROGRAM" "$TEMPORARY_FOLDER/$package_name/install.sh" "$@" >"$TEMPORARY_FOLDER/out" 2>&1
  fi
  EXIT_STATUS=$?
}
changed() { find "$TEST_HOME" -type f | wc -l | tr -d ' '; cat "$CALLS"; }
json() { sed -n "s/.*\"$1\": *\"\\{0,1\\}\\([a-z ]*\\).*/\\1/p" "$TAP_JSON_FILE" | head -1; }
line() { sed -n "s/^ \\[.\\] *\\([0-9]*\\)  $1 .*/\\1/p" "$TEMPORARY_FOLDER/out" | head -1; }  # the number of a line
mark() { sed -n "s/^ \\[\\(.\\)\\] *[0-9]*  $1 .*/\\1/p" "$TEMPORARY_FOLDER/out" | head -1; }  # x or a space

# --- Linux ------------------------------------------------------------------------------------------------------------
echo "Linux: nothing before the answer"
TAP_JSON_FILE=$TEST_HOME/.config/ward-beck-audio-tap/tap.json
new_home; run lin - --profile full
eq "new install, no terminal, no --yes: exit 2" "$EXIT_STATUS" 2
eq "  nothing written, nothing run" "$(changed)" 0
says "  it says to give --yes" "give --yes"
run lin "" --profile full
eq "the input ends at the question: exit 2" "$EXIT_STATUS" 2
eq "  nothing written, nothing run" "$(changed)" 0
run lin "n\n" --profile full
eq "n: exit 2" "$EXIT_STATUS" 2
eq "  nothing written, nothing run" "$(changed)" 0
run lin - --profile full --without nonsense
eq "a name that is not on the list: exit 2, nothing run" "$EXIT_STATUS $(changed)" "2 0"
# the question is one, after the profile menu
run lin "2\nn\n"
eq "the profile menu, then the one question" "$(grep -c 'Enter = go on' "$TEMPORARY_FOLDER/out")" 1
eq "  nothing written, nothing run" "$(changed)" 0

echo "Linux: Enter"
run lin "\n" --profile full
eq "installs" "$EXIT_STATUS" 0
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
[ -x "$TEST_HOME/.local/bin/ward-beck-audio-tap" ] && pass "the Tap" || bad "no Tap"
# The capabilities go to whoever may run the file: nothing for "other" (security audit L13), also on an earlier install.
mode_of() { stat -c %a "$1"; }
eq "  mode 750" "$(mode_of "$TEST_HOME/.local/bin/ward-beck-audio-tap")" 750
mkdir -p "$TEST_HOME/.local/bin/ward-beck.processes"
printf 'old\n' > "$TEST_HOME/.local/bin/ward-beck.processes/ward-beck-old"; chmod 755 "$TEST_HOME/.local/bin/ward-beck.processes/ward-beck-old" "$TEST_HOME/.local/bin/ward-beck-audio-tap"
ln "$TEST_HOME/.local/bin/ward-beck-audio-tap" "$TEST_HOME/.local/bin/ward-beck.processes/ward-beck-faders"
run lin - --yes
eq "  an update: the new binary 750" "$(mode_of "$TEST_HOME/.local/bin/ward-beck-audio-tap")" 750
eq "  an update: the old binary a running process holds, 750" "$(mode_of "$TEST_HOME/.local/bin/ward-beck.processes/ward-beck-faders")" 750
eq "  an update: an older link, 750" "$(mode_of "$TEST_HOME/.local/bin/ward-beck.processes/ward-beck-old")" 750

echo "Linux: the firewall opens exactly the profile's rows of tap-ports.tsv (Tap #83)"
# What the table says, read here on its own: a profile opens its tier and the tiers below (listen < full < lab), snmp
# rows with full and lab when SNMP is on (it is with --yes). The Tap binds 0.0.0.0 from the same rows (cargo test -p
# wbs-common: each_control_port_binds_what_its_profile_opens), so what listens on every interface is what is opened.
table_rows() {  # table_rows <profile>: "protocol port" a line, sorted
  awk -v profile="$1" '$1 !~ /^#/ && NF >= 8 {
    tier = $1; opened = 0
    if (tier == "listen") opened = (profile == "listen" || profile == "full" || profile == "lab")
    if (tier == "full" || tier == "snmp") opened = (profile == "full" || profile == "lab")
    if (tier == "lab") opened = (profile == "lab")
    if (opened) print $2, $3 }' "$ROOT/SUB MODULE - core/linux/tap-ports.tsv" | sort
}
firewall_opened() {  # what the installer opened in the uncomplicated firewall, as "protocol port", sorted
  sed -n 's/^sudo -n ufw allow proto \([a-z]*\) to \([^ ]*\) port \([0-9:]*\) .*/\1 \2 \3/p' "$CALLS" \
    | awk '{ port = $3; gsub(":", "-", port); print ($2 == "any" ? $1 : "rtp"), port }' | sort
}
for profile in local listen full lab; do
  new_home; run lin - --profile "$profile" --yes
  eq "$profile: installs" "$EXIT_STATUS" 0
  eq "$profile: the ufw rules equal the table" "$(firewall_opened | paste -sd' ')" "$(table_rows "$profile" | paste -sd' ')"
done
eq "full opens the control ports it announces on" "$(new_home; run lin - --profile full --yes; firewall_opened | grep -cE '^(tcp (9000|901[0-7])|udp 9017)$')" 10

echo "Linux: --yes"
new_home; run lin - --profile full --yes
eq "installs with no terminal" "$EXIT_STATUS" 0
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
printf '{"profile": "full"}\n' > "$TAP_JSON_FILE"; run lin - --yes
eq "an update of a tap.json with no SNMP in it: on" "$(json snmp)" true
new_home; run lin - --profile full --yes --without chrony
not_ran "--without chrony: no chrony" "chrony"
new_home; run lin - --profile full --yes --no-snmp
eq "--no-snmp: no SNMP" "$(json snmp)" false

echo "Linux: numbers"
new_home; run lin "n\n" --profile full
all="$(line gstreamer) $(line caps) $(line browsers) $(line firewall) $(line bridge) $(line udev)"
CHRONY_LINE=$(line chrony)
eq "chrony is the last line, and on" "$(mark chrony)/$CHRONY_LINE" "x/$(grep -cE '^ \[.\]' "$TEMPORARY_FOLDER/out")"
run lin "99\nabc\n$all $CHRONY_LINE $(line snmp)\n" --profile full
eq "a wrong number and a word are asked again; then it installs" "$EXIT_STATUS" 0
not_ran "every line left out: no sudo at all" "^sudo"
not_ran "  no bridge" "enable xtm-audio-bridge"
for wanted_line in "GStreamer not installed" "chrony not installed" "PTP permission left out" "Browser policy left out" "Firewall (ufw) left as it is" "audio bridge left out" "SNMP not installed"; do says "  it says: $wanted_line" "$wanted_line"; done
[ -x "$TEST_HOME/.local/bin/ward-beck-audio-tap" ] && pass "  the Tap is installed" || bad "no Tap"
eq "  kept in tap.json" "$(json snmp)/$(json left_out | tr ' ' '\n' | grep -v '^udev$' | sort | tr '\n' ' ')" "false/bridge browsers caps firewall gstreamer "
new_home; run lin "$CHRONY_LINE\n" --profile full
not_ran "chrony's number leaves it out" "chrony"
ran "  the rest is done" "^sudo -n setcap"
run lin "n\n" --profile full; new_home; run lin "$(line snmp)\n" --profile full
eq "SNMP's number leaves it out" "$(json snmp)/$(json left_out)" "false/"

echo "Linux: an update starts with every line on again"
new_home; run lin "$(line firewall)\n" --profile full
run lin -
eq "no terminal, no --yes: it goes on" "$EXIT_STATUS" 0
ran "  the firewall is on again" "ufw allow"
eq "  and SNMP" "$(json snmp)/$(json left_out)" "true/"
run lin - --yes --without firewall
not_ran "--without leaves it out" "ufw"
run lin - --yes
ran "  the next update puts it in again" "ufw allow"
rm -f "$STAND_IN_FOLDER/pw-loopback"; printf '{"profile": "full", "snmp": true, "left_out": "bridge"}\n' > "$TAP_JSON_FILE"; run lin - --yes
eq "a choice for a line that is not on this list stays" "$(json left_out)" bridge
stub pw-loopback
printf '{"profile": "full", "snmp": false}\n' > "$TAP_JSON_FILE"; run lin -
eq "an install from before the list: SNMP on too" "$EXIT_STATUS/$(json snmp)" "0/true"

echo "Linux: CONDITIONING (XTM.WBSps.ca#200)"
CONDITIONING=$TEST_HOME/.local/share/ward-beck-audio-tap/conditioning
DROP_IN=$TEST_HOME/.config/systemd/user/ward-beck-audio-tap.service.d/conditioning.conf
# Docker with Compose, and a user who is not in the group docker. The stand-in logs no probe ("compose version", "info").
printf '#!%s\ncase "$1 $2" in "compose version"|"info ") exit 0 ;; esac\necho "docker $*" >> "$CALLS"\n' "$BASH_PROGRAM" > "$STAND_IN_FOLDER/docker"
rm -f "$STAND_IN_FOLDER/id"; ID_PROGRAM=$(command -v id)
printf '#!%s\ncase "$1" in -un) echo tester ;; -nG) echo tester ;; *) exec "%s" "$@" ;; esac\n' "$BASH_PROGRAM" "$ID_PROGRAM" > "$STAND_IN_FOLDER/id"; chmod +x "$STAND_IN_FOLDER/id"
new_home; run lin "n\n" --profile full
eq "full profile with Docker: the line, marked" "$(mark conditioning)" x
says "  it names the rights of root" "gives the rights of root"
new_home; run lin "n\n" --profile local
eq "local profile: no line" "$(line conditioning)" ""
new_home; run lin "n\n" --profile full --modules router
eq "the module left out: no line" "$(line conditioning)" ""
new_home; run lin "\n" --profile full --modules all
eq "Enter: installs" "$EXIT_STATUS" 0
[ -x "$CONDITIONING/apply.sh" ] && [ -f "$CONDITIONING/compose.yml" ] && pass "  the compose file and the APPLY program" || bad "no conditioning folder"
ran "  the containers are started" "^docker compose .*compose.yml up -d"
ran "  asked at a terminal: the group docker" "^sudo -n usermod -aG docker "
eq "  the rule for the MXL folder" "$(grep -c "^d $TEMPORARY_FOLDER/mxl 0755 tester " "$CALLS.piped")" 1
eq "  the Tap is told the program" "$(grep -c "WBS_CONDITIONING_APPLY=$CONDITIONING/apply.sh" "$DROP_IN")" 1
eq "  and the folder of the MXL domains" "$(grep -c "MXL_DOMAIN_DIRECTORY=$TEMPORARY_FOLDER/mxl" "$DROP_IN")" 1
echo keep > "$CONDITIONING/.env"; run lin - --yes
eq "an update keeps APPLY's .env" "$(cat "$CONDITIONING/.env")" keep
not_ran "  --yes alone does not add the group docker" "usermod -aG docker"
says "  it says what that leaves out" "APPLY cannot restart the containers"
run lin "" --yes
not_ran "  --yes at a terminal does not add it either" "usermod -aG docker"
run lin - --yes --with conditioning
ran "  --with conditioning adds it" "^sudo -n usermod -aG docker "
# A split Tap that runs: a rolling upgrade keeps the old environment, so a new drop-in needs a restart
stub systemctl 'case "$*" in *MainPID*) echo 4242 ;; esac'
stub curl 'echo "{\"mode\": \"racks\", \"pid\": 4242, \"started\": true, \"state\": \"done\"}"'
run lin - --yes
ran "split Tap, drop-in unchanged: rolling upgrade" "^curl .*api/processes/upgrade"
rm "$DROP_IN"; run lin - --yes
ran "split Tap, new drop-in: the service restarts" "^systemctl --user restart ward-beck-audio-tap.service"
not_ran "  and no rolling upgrade" "api/processes/upgrade"
stub systemctl
stub curl 'exit 1'
# APPLY itself, with the docker stand-in
: > "$CALLS"
env -i PATH="$STAND_IN_FOLDER:/usr/bin:/bin" CALLS="$CALLS" CC_SIMD=avx2 CC_READ_OFFSET_GRAINS=3 sh "$CONDITIONING/apply.sh" color-corrector >"$TEMPORARY_FOLDER/out" 2>&1
ran "APPLY: the colour corrector is made again" "^docker compose .*up -d --force-recreate color-corrector$"
eq "  its start settings are kept" "$(tr '\n' ' ' < "$CONDITIONING/.env")" "CC_SIMD=avx2 CC_READ_OFFSET_GRAINS=3 "
: > "$CALLS"
env -i PATH="$STAND_IN_FOLDER:/usr/bin:/bin" CALLS="$CALLS" sh "$CONDITIONING/apply.sh" frame-rate-converter >"$TEMPORARY_FOLDER/out" 2>&1
ran "APPLY: the frame rate converter restarts" "^docker compose .*restart frame-rate-converter$"
echo keep > "$CONDITIONING/.env"
mkdir -p "$TEMPORARY_FOLDER/tmpfiles"; : > "$TEMPORARY_FOLDER/tmpfiles/ward-beck-audio-tap-mxl.conf"
run lin - --yes --without conditioning
ran "--without: the containers stop" "^docker compose .*compose.yml down"
ran "  the rule for the MXL folder goes" "^sudo -n rm -f $TEMPORARY_FOLDER/tmpfiles/ward-beck-audio-tap-mxl.conf$"
says "  it names the volumes that stay" "docker volume rm conditioning_color-corrector-state"
[ ! -e "$CONDITIONING" ] && [ ! -e "$DROP_IN" ] && pass "  the folder and the drop-in go" || bad "conditioning stays"
run lin - --yes
env -i HOME="$TEST_HOME" PATH="$STAND_IN_FOLDER" CALLS="$CALLS" TAP_TMPFILES="$TEMPORARY_FOLDER/tmpfiles" "$BASH_PROGRAM" "$ROOT/linux/uninstall.sh" </dev/null >"$TEMPORARY_FOLDER/out" 2>&1
ran "uninstall: the containers stop" "^docker compose .*compose.yml down$"
ran "  the rule for the MXL folder goes" "^sudo rm -f $TEMPORARY_FOLDER/tmpfiles/ward-beck-audio-tap-mxl.conf$"
[ ! -e "$CONDITIONING" ] && pass "  the folder goes" || bad "conditioning stays"
run lin - --yes; : > "$CALLS"
env -i HOME="$TEST_HOME" PATH="$STAND_IN_FOLDER" CALLS="$CALLS" TAP_TMPFILES="$TEMPORARY_FOLDER/tmpfiles" "$BASH_PROGRAM" "$ROOT/linux/uninstall.sh" --purge </dev/null >"$TEMPORARY_FOLDER/out" 2>&1
ran "uninstall --purge: the volumes go too" "^docker compose .*compose.yml down --volumes$"
echo "Linux: FRAME RATE MOTION on a GPU (Graphics Processing Unit), XTM.WBSps.ca#388"
MOTION=$CONDITIONING/compose.gpu.yml
IDENTIFIER_OLD=GPU-00000000-aaaa-0000-0000-000000000001; IDENTIFIER_TURING=GPU-00000000-bbbb-0000-0000-000000000002
IDENTIFIER_NEW=GPU-00000000-cccc-0000-0000-000000000003
# graphics <a line of nvidia-smi> …: the GPUs of this computer; no_graphics: no NVIDIA driver
graphics() {
  printf '%s\n' "$@" > "$TEMPORARY_FOLDER/graphics"
  printf '#!%s\n[ "$1" = --query-gpu=compute_cap,uuid,name ] || exit 2\ncat "%s"\n' "$BASH_PROGRAM" "$TEMPORARY_FOLDER/graphics" > "$STAND_IN_FOLDER/nvidia-smi"; chmod +x "$STAND_IN_FOLDER/nvidia-smi"
}
no_graphics() { rm -f "$STAND_IN_FOLDER/nvidia-smi"; }
toolkit() { stub nvidia-container-runtime-hook; }
no_toolkit() { rm -f "$STAND_IN_FOLDER/nvidia-container-runtime-hook"; }
refused() {  # refused <what> <reason>: --with motion stops before anything is changed
  new_home; run lin - --yes --profile full --with motion
  eq "$1: --with motion stops, nothing changed" "$EXIT_STATUS $(changed)" "2 0"
  says "  it says why" "$2"
  new_home; run lin "n\n" --profile full
  eq "  no line" "$(line motion)" ""
}
toolkit; no_graphics
refused "no NVIDIA driver" "nvidia-smi not found"
not_offered() { grep -c "MOTION on the GPU is not offered" "$TEMPORARY_FOLDER/out"; }
eq "  without --with motion not a word about it" "$(not_offered)" 0
graphics "6.1, $IDENTIFIER_OLD, NVIDIA GeForce GTX 1060 6GB"
refused "a GPU that is too old" "NVIDIA GeForce GTX 1060 6GB has 6.1"
eq "  the list says why it is not offered" "$(not_offered)" 1
graphics "7.0, $IDENTIFIER_OLD, Tesla V100"
refused "7.0 is less than 7.5" "Tesla V100 has 7.0"
graphics "[N/A], $IDENTIFIER_OLD, Some GPU"
refused "no compute capability told" "Some GPU has [N/A]"
graphics "8.6, 0;reboot, Some GPU"
refused "an identifier of another form" "compute capability 7.5"
graphics ""
refused "no GPU" "nvidia-smi lists none"
printf '#!%s\necho "NVIDIA-SMI has failed"; exit 9\n' "$BASH_PROGRAM" > "$STAND_IN_FOLDER/nvidia-smi"
refused "the driver does not run" "does not tell the compute capability"
graphics "8.6, $IDENTIFIER_NEW, NVIDIA RTX A4000"; no_toolkit
refused "no container toolkit" "NVIDIA Container Toolkit is not installed"
toolkit
new_home; run lin - --yes --profile local --with motion
eq "no line conditioning: --with motion stops, nothing changed" "$EXIT_STATUS $(changed)" "2 0"
says "  it says why" "it needs the line conditioning"

new_home; run lin - --yes --profile full
eq "a supported GPU, nobody chose: the line, not marked" "$EXIT_STATUS/$(mark motion)" "0/ "
[ ! -e "$MOTION" ] && pass "  no GPU for the converter" || bad "a compose.gpu.yml nobody chose"
ran "  the containers start with compose.yml alone" "conditioning/compose.yml up -d$"
eq "  it is not in left_out" "$(json left_out)" ""
new_home; run lin "n\n" --profile full; motion_line=$(line motion)
new_home; run lin "$motion_line\n" --profile full
eq "its number puts it in" "$EXIT_STATUS/$(grep -c "device_ids: \[\"$IDENTIFIER_NEW\"\]" "$MOTION")" "0/1"
ran "  the containers start with both files" "^docker compose .*compose.yml -f .*compose.gpu.yml up -d$"
says "  it names the GPU" "the converter has the GPU NVIDIA RTX A4000"
run lin - --yes
eq "an update keeps it" "$(mark motion)/$(grep -c "$IDENTIFIER_NEW" "$MOTION")" "x/1"
: > "$CALLS"
apply() { env -i PATH="$STAND_IN_FOLDER:/usr/bin:/bin" CALLS="$CALLS" "$@" sh "$CONDITIONING/apply.sh" frame-rate-converter >"$TEMPORARY_FOLDER/out" 2>&1; }
printf '#!%s\ncase "$1 $2" in "compose version"|"info ") exit 0 ;; esac\necho "docker $* [$COMPOSE_FILE]" >> "$CALLS"\n' "$BASH_PROGRAM" > "$STAND_IN_FOLDER/docker"
apply
ran "  APPLY reads both files" "restart frame-rate-converter \[$CONDITIONING/compose.yml:$MOTION\]$"
: > "$CALLS"; apply WBS_CONDITIONING_COMPOSE=/own.yml
ran "  APPLY with the user's own list: that list" "restart frame-rate-converter \[/own.yml\]$"
run lin - --yes --without motion
[ "$EXIT_STATUS" = 0 ] && [ ! -e "$MOTION" ] && pass "--without motion takes the GPU away" || bad "compose.gpu.yml stays"
: > "$CALLS"; apply
ran "  APPLY reads compose.yml alone" "restart frame-rate-converter \[$CONDITIONING/compose.yml\]$"
graphics "6.1, $IDENTIFIER_OLD, NVIDIA GeForce GTX 1060 6GB" "7.5, $IDENTIFIER_TURING, NVIDIA GeForce RTX 2060" "12.0, $IDENTIFIER_NEW, NVIDIA GeForce RTX 5080"
run lin - --yes --with motion
eq "several GPUs: the first supported one" "$EXIT_STATUS/$(grep -c "device_ids: \[\"$IDENTIFIER_TURING\"\]" "$MOTION")" "0/1"
graphics "12.0, $IDENTIFIER_NEW, NVIDIA GeForce RTX 5080"; run lin - --yes
eq "another GPU, 12.0: an update takes it" "$(grep -c "$IDENTIFIER_NEW" "$MOTION")" 1
# The merged files as Docker Compose reads them, where it is installed (it starts nothing and needs no Docker service)
if docker compose version >/dev/null 2>&1; then
  docker compose --project-directory "$CONDITIONING" -f "$CONDITIONING/compose.yml" -f "$MOTION" config --format json > "$TEMPORARY_FOLDER/out" 2>&1
  eq "docker compose config: the converter alone gets the GPU" "$(python3 -I -c 'import json, sys
services = json.load(open(sys.argv[1]))["services"]
converter = services["frame-rate-converter"]
print(converter["deploy"]["resources"]["reservations"]["devices"], converter["environment"], "deploy" in services["color-corrector"])' "$TEMPORARY_FOLDER/out" 2>&1)" \
    "[{'capabilities': ['gpu', 'compute', 'utility'], 'driver': 'nvidia', 'device_ids': ['$IDENTIFIER_NEW']}] {'FRC_GPU': '0'} False"
else echo "  --  docker compose config: not run (no Docker Compose here)"; fi
no_toolkit; run lin - --yes
eq "the toolkit is gone at an update: it goes on without the GPU" "$EXIT_STATUS/$([ -e "$MOTION" ] && echo there)" "0/"
says "  it says why" "without the GPU it had, so MOTION blends: the NVIDIA Container Toolkit is not installed"
toolkit
# Docker refuses the graphics unit (an old driver, or no restart after the toolkit), then refuses everything
printf '#!%s\ncase "$1 $2" in "compose version"|"info ") exit 0 ;; esac\necho "docker $*" >> "$CALLS"\ncase "$*" in *compose.gpu.yml*) exit 1 ;; esac\n' "$BASH_PROGRAM" > "$STAND_IN_FOLDER/docker"
run lin - --yes --with motion
eq "Docker refuses the GPU: the install goes on, no GPU file" "$EXIT_STATUS/$(find "$CONDITIONING" -name "compose.gpu.yml*" | wc -l)" "0/0"
ran "  the containers start without it" "conditioning/compose.yml up -d$"
says "  it says so" "runs without one and blends"
printf '#!%s\ncase "$1 $2" in "compose version"|"info ") exit 0 ;; esac\nexit 1\n' "$BASH_PROGRAM" > "$STAND_IN_FOLDER/docker"
run lin - --yes --with motion
eq "Docker starts nothing: the choice stays" "$EXIT_STATUS/$(find "$CONDITIONING" -name "compose.gpu.yml*")" "0/$MOTION"
says "  the command to start them names both files" "-f $MOTION up -d)"
no_graphics; no_toolkit
# The menu of a terminal shows the short label only on the lines not under the cursor: it names the rights too
( . "$ROOT/linux/install-list.sh"; list_add bridge yes one; list_add conditioning yes two; list_draw 0 ) >"$TEMPORARY_FOLDER/out" 2>&1
says "the menu's short line names the rights of root" "CONDITIONING in Docker (rights of root)"
grep -q 'cp -r linux/conditioning ' "$ROOT/.github/workflows/release.yml" && pass "the Linux download holds conditioning/" || bad "release.yml leaves conditioning/ out"
no_docker
rm -f "$STAND_IN_FOLDER/id"; ln -s "$ID_PROGRAM" "$STAND_IN_FOLDER/id"

echo "Linux: real-time priority (the group pipewire)"
GROUPS_NOW=$TEMPORARY_FOLDER/groups; echo tester > "$GROUPS_NOW"; export GROUPS_NOW
LIMITS_FOLDER=$TEMPORARY_FOLDER/limits; mkdir -p "$LIMITS_FOLDER/limits.d"
rm -f "$STAND_IN_FOLDER/id"; ID_PROGRAM=$(command -v id)
stub getent 'case "$2" in pipewire) echo "pipewire:x:118:"; exit 0 ;; esac; exit 2'
printf '#!%s\ncase "$1" in -un) echo tester ;; -nG) cat "%s" ;; *) exec "%s" "$@" ;; esac\n' "$BASH_PROGRAM" "$GROUPS_NOW" "$ID_PROGRAM" > "$STAND_IN_FOLDER/id"; chmod +x "$STAND_IN_FOLDER/id"
export TAP_LIMITS=$LIMITS_FOLDER
new_home; run lin "n\n" --profile full
eq "the group gives no priority: no line" "$(line realtime)" ""
echo '#@pipewire - rtprio 95' > "$LIMITS_FOLDER/limits.d/25-pw-rlimits.conf"; run lin "n\n" --profile full
eq "the limit is commented out: no line" "$(line realtime)" ""
printf '# PipeWire\n@pipewire   - rtprio  95\n@pipewire   - nice    -19\n' > "$LIMITS_FOLDER/limits.d/25-pw-rlimits.conf"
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
grep -q "Log out and log in again" "$TEMPORARY_FOLDER/out" && bad "  and no login line" || pass "  and no login line"
run lin -
ran "  an update puts it in again (every line starts on)" "usermod"
new_home; echo "tester pipewire" > "$GROUPS_NOW"; run lin "\n" --profile full
eq "in the group already: no line, nothing run" "$(line realtime)$(grep -c usermod "$CALLS")" 0
rm -f "$STAND_IN_FOLDER/getent"; echo tester > "$GROUPS_NOW"; run lin "\n" --profile full
eq "no such group: no line, nothing run" "$(line realtime)$(grep -c usermod "$CALLS")" 0
unset TAP_LIMITS; rm -f "$STAND_IN_FOLDER/id"; ln -s "$ID_PROGRAM" "$STAND_IN_FOLDER/id"

echo "Linux: the XTM"
new_home; run lin-site "\n" --profile local
[ -f "$TEST_HOME/.local/share/ward-beck-audio-tap/site/index.html" ] && pass "Enter installs it" || bad "no site"
run lin -
[ -f "$TEST_HOME/.local/share/ward-beck-audio-tap/site/index.html" ] && pass "the plain download keeps it" || bad "site lost"
run lin-site "$(run lin-site "n\n"; line site)\n"
[ -e "$TEST_HOME/.local/share/ward-beck-audio-tap/site" ] && bad "the site is left" || pass "its number leaves it out"
run lin-site - --yes
[ -f "$TEST_HOME/.local/share/ward-beck-audio-tap/site/index.html" ] && pass "an update puts it in again" || bad "the update left it out"
run lin-site - --yes --no-site
[ -e "$TEST_HOME/.local/share/ward-beck-audio-tap/site" ] && bad "the site is left" || pass "--no-site leaves it out"
run lin-site - --yes --site
[ -f "$TEST_HOME/.local/share/ward-beck-audio-tap/site/index.html" ] && pass "--site puts it in" || bad "no site"

echo "Linux: the OBS plugin"
PLUGIN_FILE=$TEST_HOME/.config/obs-studio/plugins/wbs-tap/bin/64bit/wbs-tap.so
new_home; run lin - --profile local --yes
grep -q "  obs  " "$TEMPORARY_FOLDER/out" && bad "no OBS: no line" || pass "no OBS: no line"
[ -e "$PLUGIN_FILE" ] && bad "  and no plugin" || pass "  and no plugin"
run lin - --yes --with obs
[ -f "$PLUGIN_FILE" ] && pass "--with obs: installed before OBS is there" || bad "no plugin"
new_home; mkdir -p "$TEST_HOME/.config/obs-studio"; run lin "\n" --profile local
[ -f "$PLUGIN_FILE" ] && pass "OBS is here: Enter installs it" || bad "no plugin"
run lin "$(run lin "n\n"; line obs)\n"
[ -e "$PLUGIN_FILE" ] && bad "the plugin is left" || pass "its number takes it away"
run lin - --yes
eq "  an update puts it in again" "$([ -e "$PLUGIN_FILE" ] && echo there)/$(json left_out)" "there/"

echo "Linux: the install choice of modules (tap-modules.sh, Tap #84)"
modules_in_json() { tr -d ' \n' < "$TAP_JSON_FILE" | sed -n 's/.*"modules":\(\[[^]]*\]\).*/\1/p'; }
new_home; run lin - --profile full --yes
eq "--yes and no --modules: every module, no key" "$EXIT_STATUS/$(modules_in_json)" "0/"
new_home; run lin - --profile full --yes --modules router
eq "--modules: kept in tap.json" "$EXIT_STATUS/$(modules_in_json)" '0/["router"]'
run lin - --yes
eq "  an upgrade keeps the choice" "$(modules_in_json)" '["router"]'
run lin - --yes --modules Intercom,router
eq "  --modules again replaces it; a bucket in any case" "$(modules_in_json)" '["INTERCOM","router"]'
run lin - --yes --modules all
eq "  --modules all: every module" "$(modules_in_json)" '[]'
printf '# mine\nrouter  faders # two\n\nTONES\n' > "$TEMPORARY_FOLDER/modules.txt"
new_home; run lin - --profile full --yes --modules-file "$TEMPORARY_FOLDER/modules.txt"
eq "--modules-file: its names, comments left out" "$(modules_in_json)" '["router","faders","TONES"]'
new_home; run lin - --profile full --yes --modules nonsense
eq "a wrong name: exit 2, nothing written or run" "$EXIT_STATUS $(changed)" "2 0"
says "  it names the buckets" "INTERCOM"
new_home; run lin "\n\n" --profile full
eq "a new install on a terminal asks; Enter is every module" "$EXIT_STATUS/$(modules_in_json)" '0/[]'
says "  the question" "Enter = every module"
new_home; run lin "\n99\n3 intercom\n" --profile full
eq "numbers and names pick buckets (a wrong one is asked again)" "$EXIT_STATUS/$(modules_in_json)" '0/["OUTPUTS","INTERCOM"]'
run lin "\n"
eq "  an update does not ask" "$(grep -c 'Enter = every module' "$TEMPORARY_FOLDER/out")/$(modules_in_json)" '0/["OUTPUTS","INTERCOM"]'

run lin - --yes --modules filters
eq "  a module and a bucket of one word: the case says which" "$(modules_in_json)" '["filters"]'
run lin - --yes --modules Filters
eq "  in another case it is the bucket" "$(modules_in_json)" '["FILTERS"]'
run lin - --yes --modules TIMING,Games
eq "  an old bucket name becomes the names that hold its modules" "$(modules_in_json)" '["TIMERS","SYNCH","CLOCKS","SHOWS"]'
new_home; run lin - --profile full --yes --modules INTERCOM --snmp
says "  what a pick brings is said" "also starts filters, needed by coms"
says "  SNMP on with its module left out is said" "SNMP needs the module(s) snmp"
# The array that the Tap writes after a change in SETTINGS is on several lines; with no python3 the installer still replaces it
new_home; mkdir -p "$(dirname "$TAP_JSON_FILE")"; printf '{\n  "modules": [\n    "router",\n    "coms"\n  ],\n  "profile": "full"\n}\n' > "$TAP_JSON_FILE"
mv "$STAND_IN_FOLDER/python3" "$TEMPORARY_FOLDER/python3.aside"
run lin - --yes --modules paging
eq "no python3: an array on several lines is replaced" "$EXIT_STATUS/$(modules_in_json)/$(grep -c coms "$TAP_JSON_FILE")" '0/["paging"]/0'
mv "$TEMPORARY_FOLDER/python3.aside" "$STAND_IN_FOLDER/python3"

# --- long lines -------------------------------------------------------------------------------------------------------
echo "Long lines break between words"
# shown <COLUMNS, or empty for none>: the list with one long line of each kind, on an output that is no terminal
shown() {
  env -i PATH="$STAND_IN_FOLDER" ${1:+COLUMNS="$1"} "$BASH_PROGRAM" -c 'set -euo pipefail; . "$1"
    list_always "alpha bravo charlie delta echo foxtrot golf hotel"
    list_add site yes "india juliett kilo lima mike november oscar papa"
    list_show' shown "$ROOT/linux/install-list.sh" </dev/null >"$TEMPORARY_FOLDER/out" 2>&1
}
shown 40
eq "40 columns: whole words, next lines under the text" "$(tail -n +2 "$TEMPORARY_FOLDER/out")" \
'  •     alpha bravo charlie delta echo
        foxtrot golf hotel
 [x]  1  site        india juliett kilo
                     lima mike november
                     oscar papa'
shown ""
eq "a log: one line each" "$(tail -n +2 "$TEMPORARY_FOLDER/out")" \
'  •     alpha bravo charlie delta echo foxtrot golf hotel
 [x]  1  site        india juliett kilo lima mike november oscar papa'

# --- macOS ------------------------------------------------------------------------------------------------------------
echo "macOS"
TAP_JSON_FILE="$TEST_HOME/Library/Application Support/Ward-Beck Audio Tap/tap.json"
APPLICATION_FOLDER="$TEST_HOME/Library/Application Support/Ward-Beck/Audio Tap"
new_home; run mac - --profile full
eq "new install, no terminal, no --yes: exit 2, nothing written or run" "$EXIT_STATUS $(changed)" "2 0"
run mac "n\n" --profile full
eq "n: exit 2, nothing written or run" "$EXIT_STATUS $(changed)" "2 0"
grep -q chrony "$TEMPORARY_FOLDER/out" && bad "a clock line" || pass "no clock service on the list"
run mac "\n" --profile full
eq "Enter installs" "$EXIT_STATUS" 0
ran "GStreamer" "^brew install gstreamer"
ran "the firewall" "^sudo .*socketfilterfw --unblockapp"
ran "the browser policy" "^sudo defaults write"
ran "the LaunchAgent" "^launchctl bootstrap"
eq "tap.json" "$(json profile)/$(json snmp)/$(json left_out)/$(json test_mode)" "full/true//false"
new_home; run mac "n\n" --profile full
run mac "$(line gstreamer) $(line firewall) $(line browsers) $(line snmp)\n" --profile full
eq "every line left out: installs" "$EXIT_STATUS" 0
not_ran "  no brew, no sudo" "^(brew|sudo)"
eq "  kept in tap.json" "$(json snmp)/$(json left_out)" "false/gstreamer firewall browsers"
[ -x "$APPLICATION_FOLDER/ward-beck-audio-tap" ] && pass "  the Tap is installed" || bad "no Tap"
run mac -
eq "an update with no terminal goes on" "$EXIT_STATUS" 0
ran "  every line on again" "^sudo .*socketfilterfw --unblockapp"
run mac - --yes --without firewall,browsers
not_ran "--without leaves them out" "socketfilterfw|defaults write"
new_home; run mac - --profile full --yes
eq "--yes: SNMP" "$(json snmp)" true
new_home; run mac - --profile full --yes --modules router
eq "macOS --modules: kept in tap.json" "$EXIT_STATUS/$(modules_in_json)" '0/["router"]'
run mac - --yes
eq "  an upgrade keeps the choice" "$(modules_in_json)" '["router"]'
run mac - --yes --modules INTERCOM
eq "  --modules again replaces it" "$(modules_in_json)" '["INTERCOM"]'
says "  what a pick brings is said" "also starts filters, needed by coms"
new_home; run mac "\n\n" --profile full
says "  a new install on a terminal asks" "Enter = every module"
new_home; run mac - --profile full --yes --modules nonsense
eq "  a wrong name: exit 2, nothing written or run" "$EXIT_STATUS $(changed)" "2 0"
new_home; run mac - --profile full --yes --snmp
eq "--snmp: SNMP" "$(json snmp)" true
run mac -
eq "  an update keeps it" "$(json snmp)" true
new_home; run mac-site - --profile local --yes
[ -f "$APPLICATION_FOLDER/site/index.html" ] && pass "--yes installs the XTM of the -site download" || bad "no site"
ran "local: the firewall blocks the Tap" "^sudo .*socketfilterfw --blockapp"
run mac-site - --no-site --yes
[ -e "$APPLICATION_FOLDER/site" ] && bad "the site is left" || pass "--no-site removes it"

echo
if [ "$fail" = 0 ]; then echo "install-list: all passed"; else echo "install-list: FAILED"; fi
exit "$fail"
