#!/usr/bin/env bash
# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
# Installer for Ward-Beck Audio Tap daemon & systemd user service.
#
#   bash install.sh             the Tap; with the XTM (Ward-Beck XTM console) too when this download has site/ beside it (the -site package)
#   bash install.sh --site      the Tap with the XTM ("Tap with benefits": http://localhost:8467/ is the XTM, offline)
#   bash install.sh --no-site   the Tap only (a site installed before is removed)
#   bash install.sh --companions  also capture every Bitfocus Companion plugin onto this computer, with its credits
#   bash install.sh --snmp      with SNMP (Simple Network Management Protocol): MIB (Management Information Base)
#                               receivers, and an agent on UDP (User Datagram Protocol) 161 sending the IS-12 tree and
#                               tallies
#   bash install.sh --no-snmp   without it (every line starts ticked)
#   bash install.sh --spectrolith     with the spectrolith (BS.1770 meters + spectra of every MXL (Media eXchange Layer)
#                                     flow, its worker on the GPU (Graphics Processing Unit); docs/GPU.md §5.6)
#   bash install.sh --no-spectrolith  without it (every line starts ticked)
#   bash install.sh --profile listen|local|full|lab
#                               what the Tap may do on the network, and the firewall rules that go with it
#                               (docs/INSTALL-PROFILES.md §2, table in tap-profile.sh). A new install asks with a menu
#                               (no default); without a terminal --profile is required (exit 2). An upgrade keeps the
#                               profile in tap.json unless --profile is given.
#   bash install.sh --modules NAME[,NAME]   the modules the Tap carries: modules or buckets of tap-modules.tsv
#                               (ROUTER, INPUTS, …); "all" is every module. What is not named is not started. A new install
#                               on a terminal asks; an upgrade keeps the choice in tap.json unless this is given.
#   bash install.sh --modules-file FILE      the same names from a file ("#" starts a comment)
#   bash install.sh --yes       no question: accepts the list of changes below (for scripts; with --profile on a new install)
#   bash install.sh --without NAME[,NAME]   leaves lines of the list out
#   bash install.sh --with NAME[,NAME]      puts lines in (chrony, snmp, or one that was left out before)
#                               names: gstreamer caps realtime udev browsers firewall bridge obs snmp site nvidia spectrolith
#                               conditioning motion chrony
#   The line "conditioning" (the colour corrector and the frame rate converter of the CONDITIONING bucket, in Docker) is
#   there when Docker Compose is here, the module is picked and the profile is full or lab (or with --with conditioning).
#   Both containers listen on this computer's network. Adding you to the group docker (the rights of root) is done only
#   after the question was asked at a terminal, or with --with conditioning.
#   The line "motion" gives the frame rate converter an NVIDIA GPU, so that MOTION makes real in-between pictures. It is
#   the one line that starts unticked (--with motion, or its number), and it is there only with the line "conditioning",
#   a GPU of compute capability 7.5 (Turing) or newer and the NVIDIA Container Toolkit. An update keeps the choice.
#   --with motion on a computer that cannot do it stops with the reason (exit 2), before anything is changed.
#
# After the profile, the installer prints one list of everything it will change (packages, services, policy files,
# firewall rules) and asks one time (install-list.sh): Enter = as marked, numbers = change those lines. Nothing is
# installed or written before the answer. Every line but motion starts ticked, chrony (it takes the place of the computer's clock
# service), SNMP and the spectrolith too (user, 2026-12-17: "select all should be the default"). With no terminal and
# no --yes, an update goes on as marked and a new install stops with exit 2.
#
# The site goes to ~/.local/share/ward-beck-audio-tap/site (the binary's ~/.local/bin is no place for it; the Tap
# looks there, and the service's drop-in names it with WBS_SITE). Installing the plain package over a with-site
# install keeps the site unless --no-site is given.

set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"   # linux/ in the repository, or the unpacked download
ROOT="$(cd "$HERE/.." && pwd)"
BINARY_FOLDER="$HOME/.local/bin"
SERVICE_FOLDER="$HOME/.config/systemd/user"
DATA_FOLDER="${XDG_DATA_HOME:-$HOME/.local/share}/ward-beck-audio-tap"
DROP_IN_FOLDER="$SERVICE_FOLDER/ward-beck-audio-tap.service.d"

SITE_MODE=auto
SNMP_MODE=auto
SPECTROLITH_MODE=auto
PROFILE_FLAG=""
COMPANIONS=no
MODULES_FLAG=""
YES=no
# The one list of changes and its question
# shellcheck source-path=SCRIPTDIR
# shellcheck source=install-list.sh
. "$HERE/install-list.sh"
NAMES="gstreamer caps realtime udev browsers firewall bridge obs snmp site nvidia spectrolith conditioning motion chrony"
# Why: --snmp, --site and --spectrolith are the same choices as --with; their own code below reads these modes.
# choose <with|without> <names>
choose() {
  local name mode=yes
  list_flag "$1" "$2" "$NAMES" || exit 2
  [ "$1" = with ] || mode=no
  for name in ${2//,/ }; do
    case "$name" in snmp) SNMP_MODE=$mode ;; site) SITE_MODE=$mode ;; spectrolith) SPECTROLITH_MODE=$mode ;; esac
  done
}
while [ $# -gt 0 ]; do
  case "$1" in
    --site|--snmp|--spectrolith) choose with "${1#--}" ;;
    --no-site|--no-snmp|--no-spectrolith) choose without "${1#--no-}" ;;
    --with|--without) choose "${1#--}" "${2:-}"; shift ;;
    --with=*) choose with "${1#*=}" ;;
    --without=*) choose without "${1#*=}" ;;
    -y|--yes) YES=yes ;;
    --companions) COMPANIONS=yes ;;
    --profile) PROFILE_FLAG="${2:-}"; [ -n "$PROFILE_FLAG" ] || { echo "✘ --profile needs listen, local, full or lab"; exit 2; }; shift ;;
    --profile=*) PROFILE_FLAG="${1#--profile=}" ;;
    --modules) MODULES_FLAG="$MODULES_FLAG ${2:-}"; [ -n "${2:-}" ] || { echo "✘ --modules needs a name (a module, a bucket, or all)"; exit 2; }; shift ;;
    --modules=*) MODULES_FLAG="$MODULES_FLAG ${1#--modules=}" ;;
    --modules-file) MODULES_FILE="${2:-}"; [ -n "$MODULES_FILE" ] || { echo "✘ --modules-file needs a file"; exit 2; }; shift ;;
    --modules-file=*) MODULES_FILE="${1#--modules-file=}" ;;
    -h|--help) awk 'NR > 2 { if (!/^#/) exit; print }' "$0"; exit 0 ;;
    *) echo "✘ unknown option: $1 (--site, --no-site, --snmp, --no-snmp, --spectrolith, --no-spectrolith, --profile, --modules, --modules-file, --yes, --with, --without, --companions)"; exit 1 ;;
  esac
  shift
done
if [ "$SITE_MODE" = yes ] && [ ! -f "$HERE/site/index.html" ]; then
  echo "✘ --site: this download has no site/ (get ward-beck-audio-tap-linux-site.tar.gz)"; exit 1
fi

# The install profile, chosen before anything is installed (tap-profile.sh: the menu, tap.json, the firewall table)
# shellcheck source-path=SCRIPTDIR
# shellcheck source=tap-profile.sh
. "$HERE/tap-profile.sh"
TAP_JSON="${XDG_CONFIG_HOME:-$HOME/.config}/ward-beck-audio-tap/tap.json"
PROFILE_NOW=$(tap_profile_read "$TAP_JSON")
PROFILE=$(tap_profile_choose "$PROFILE_FLAG" "$PROFILE_NOW" yes) || exit 2
UPDATE=no; if tap_profile_valid "$PROFILE_NOW"; then UPDATE=yes; fi

# The install choice (tap-modules.sh): a wrong name stops here, before anything is installed
# shellcheck source-path=SCRIPTDIR
# shellcheck source=tap-modules.sh
. "$HERE/tap-modules.sh"
if [ -n "${MODULES_FILE:-}" ]; then
  FILE_NAMES=$(tap_modules_file "$MODULES_FILE") || exit 2
  MODULES_FLAG="$MODULES_FLAG $FILE_NAMES"
fi
MODULES_JSON=""
if [ -n "${MODULES_FLAG// /}" ]; then MODULES_JSON=$(tap_modules_json "$MODULES_FLAG") || exit 2; fi
MODULES_NOW=$(tap_modules_read "$TAP_JSON")

echo "===================================================================="
echo " Installing Ward-Beck Audio Tap"
echo "===================================================================="

# 1. The executable: the prebuilt one for this CPU (Central Processing Unit) from a release download, else built
#    from the source (Rust workspace: host/, plugin/, apps/, utils/; needs cargo: https://rustup.rs).
case "$(uname -m)" in
  x86_64|amd64) ARCH=x86_64 ;;
  aarch64|arm64) ARCH=arm64 ;;
  *) ARCH="$(uname -m)" ;;
esac
BUILD=no
if [ -f "$HERE/ward-beck-audio-tap-$ARCH" ]; then
  BINARY_SOURCE="$HERE/ward-beck-audio-tap-$ARCH"
elif [ -f "$ROOT/host/Cargo.toml" ]; then
  command -v cargo >/dev/null || { echo "✘ cargo not found. Install Rust first: https://rustup.rs"; exit 1; }
  BUILD=yes
  # shellcheck source-path=SCRIPTDIR
  # shellcheck source=build-deps.sh
  . "$HERE/build-deps.sh"
else
  echo "✘ No prebuilt binary for $ARCH in this download (have: $(cd "$HERE" && printf '%s ' ward-beck-audio-tap-*))"; exit 1
fi

# 2. The list of changes, and the one question. Up to list_ask this script only looks; it installs and writes nothing.
list_read "$TAP_JSON"
if command -v apt-get >/dev/null; then PACKAGE_INSTALL="apt-get install -y"
elif command -v dnf >/dev/null; then PACKAGE_INSTALL="dnf install -y"
elif command -v pacman >/dev/null; then PACKAGE_INSTALL="pacman -S --noconfirm"
else PACKAGE_INSTALL=""; fi
HAVE=""
OLD=ward-beck-audio-tab
OLD_HERE=no
if [ -e "$SERVICE_FOLDER/$OLD.service" ] || [ -e "$BINARY_FOLDER/$OLD" ] || [ -d "$SERVICE_FOLDER/$OLD.service.d" ]; then OLD_HERE=yes; fi
ALSA_FOLDER="$HOME/.config/ward-beck"

if [ "$BUILD" = yes ]; then
  wbs_build_missing
  if [ ${#WBS_BUILD_COMMAND[@]} -gt 0 ]; then list_always "build packages, needed to build from this checkout (sudo ${WBS_BUILD_COMMAND[*]})"; fi
  list_always "build the Tap from this checkout (cargo)"
fi
list_always "the Tap: $BINARY_FOLDER/ward-beck-audio-tap, its uninstaller and its settings ($TAP_JSON)"
list_always "its user service, started now and at every login ($SERVICE_FOLDER/ward-beck-audio-tap.service)"
[ "$OLD_HERE" = no ] || list_always "the old $OLD service and program removed, its settings kept"
[ ! -f "$ALSA_FOLDER/wbs-tap.asoundrc" ] || list_always "the ALSA card wbs_tap brought up to date ($ALSA_FOLDER)"
[ ! -f "$HERE/lab/docker-compose.mxl-demo.yml" ] || list_always "the lab profile's CBC test files ($DATA_FOLDER/lab)"
list_always "the default sound input, only if one of the Tap's own monitors holds it: back to a real input"
if [ -f "$HERE/site/index.html" ]; then
  list_add site yes "the XTM web app, offline copy ($DATA_FOLDER/site)"
elif [ "$SITE_MODE" = no ] && [ -d "$DATA_FOLDER/site" ]; then
  list_always "the XTM removed (--no-site: $DATA_FOLDER/site)"
fi
# GStreamer (optional, `ipMXL-67-30-gst`): it runs the twin transmitters (.101 …) and the GStreamer receivers. Without it the
# Tap runs as before and GET /api/ipmxl says how to add it.
case "$PACKAGE_INSTALL" in
  apt*) GSTREAMER_INSTALL="$PACKAGE_INSTALL gstreamer1.0-tools gstreamer1.0-plugins-base gstreamer1.0-plugins-good" ;;
  dnf*) GSTREAMER_INSTALL="$PACKAGE_INSTALL gstreamer1 gstreamer1-plugins-base gstreamer1-plugins-good" ;;
  pacman*) GSTREAMER_INSTALL="$PACKAGE_INSTALL gstreamer gst-plugins-base gst-plugins-good" ;;
  *) GSTREAMER_INSTALL="" ;;
esac
if command -v gst-launch-1.0 >/dev/null; then HAVE="$HAVE GStreamer"
elif [ -n "$GSTREAMER_INSTALL" ]; then list_add gstreamer yes "packages for the GStreamer streams (sudo $GSTREAMER_INSTALL)"; fi
list_add caps yes "permission for the Tap to hear PTP, UDP 319/320 and raw Ethernet (sudo setcap on the program)"
# Real-time priority for the 1 millisecond audio threads (Tap #59). PipeWire's package brings the group "pipewire" and the limits
# file that gives it rtprio, but puts nobody in the group. Offered only where both are there and this user is not in it.
# Test hook: TAP_LIMITS=<folder> stands in for the system's security limits folder.
REALTIME_GROUP=pipewire
REALTIME_USER=$(id -un)
realtime_missing() {
  getent group "$REALTIME_GROUP" >/dev/null 2>&1 || return 1
  case " $(id -nG "$REALTIME_USER" 2>/dev/null) " in *" $REALTIME_GROUP "*) return 1 ;; esac
  # the Tap asks for priority 30 (the priority constant of utils/common/src/rt.rs)
  { cat "${TAP_LIMITS:-/etc/security}"/limits.conf "${TAP_LIMITS:-/etc/security}"/limits.d/*.conf 2>/dev/null || true; } \
    | awk -v group="@$REALTIME_GROUP" '$1 == group && $2 == "-" && $3 == "rtprio" && $4 >= 30 { found = 1 } END { exit !found }'
}
if realtime_missing; then
  list_add realtime yes "real-time priority for the audio: adds you to the system group $REALTIME_GROUP (sudo usermod -aG $REALTIME_GROUP $REALTIME_USER); it works after the next login"
fi
UDEV_RULE=/etc/udev/rules.d/70-ward-beck-streamdeck.rules
[ ! -d /etc/udev/rules.d ] || list_add udev yes "device rule that lets the Tap open a Stream Deck (sudo, $UDEV_RULE)"
BROWSER_POLICY_FOLDERS=()
for browser_folder in /etc/opt/chrome /etc/chromium /etc/chromium-browser /etc/brave /etc/opt/edge; do
  if [ -d "$browser_folder" ] || [ "$browser_folder" = /etc/opt/chrome ]; then BROWSER_POLICY_FOLDERS+=("$browser_folder/policies/managed"); fi
done
list_add browsers yes "browser policy: the Ward-Beck sites may reach the Tap on this computer (sudo, ward-beck-audio-tap.json in ${BROWSER_POLICY_FOLDERS[*]})"
FIREWALL_KIND=$(tap_firewall_kind)
FIREWALL_RULES=$(tap_firewall_rules "$PROFILE" false | sed 's/^rtp /udp multicast /' | paste -sd, - | sed 's/,/, /g')
case "$PROFILE" in full|lab) FIREWALL_RULES="$FIREWALL_RULES, udp 161 with SNMP" ;; esac
if [ "$FIREWALL_KIND" != none ]; then
  list_add firewall yes "firewall rules of the $PROFILE profile (sudo $FIREWALL_KIND): ${FIREWALL_RULES:-none open, the rules of other profiles removed}"
fi
if command -v pw-loopback >/dev/null 2>&1; then
  list_add bridge yes "user service xtm-audio-bridge: the computer's sound as an input the XTM page can open"
fi
# The WBS (Ward-Beck Systems) TAP for OBS (Open Broadcaster Software, submodule OBS/): MASTER, SUB 1-8 and
# `AUX 1-4` (the auxiliary sends) in OBS Studio, and every OBS sound in the Tap.
# On the list when this user has OBS, or with --with obs (OBS may come later: the folder waits for it).
OBS_FOLDER="${XDG_CONFIG_HOME:-$HOME/.config}/obs-studio"
OBS_PLUGIN="$OBS_FOLDER/plugins/wbs-tap"
OBS_SHARED_OBJECT="$HERE/wbs-tap-obs-$ARCH.so"
if [ "$BUILD" = yes ] || [ -f "$OBS_SHARED_OBJECT" ]; then
  if command -v obs >/dev/null || [ -d "$OBS_FOLDER" ] || [[ "$LIST_WITH" == *" obs "* ]]; then
    list_add obs yes "the OBS Studio plugin WBS TAP: the console's MASTER, SUBs and AUXes in OBS, the OBS sounds in the Tap ($OBS_PLUGIN)"
  fi
fi
# SNMP (SNMP.WBSps.ca) has its own key "snmp" in tap.json. On the list ticked, like every line (user, 2026-12-17:
# "select all should be the default").
SNMP_NOW=$(sed -n 's/.*"snmp": *\(true\|false\).*/\1/p' "$TAP_JSON" 2>/dev/null | head -1 || true)
list_add snmp "$([ "$SNMP_NOW" = true ] && echo yes || echo no)" "SNMP in the Tap: MIB receivers, and an agent on UDP 161 sending the IS-12 tree and the tallies"
# The spectrolith (Tap #36) has its own key too; on the list ticked, unless --no-spectrolith
if [ "$SPECTROLITH_MODE" != no ]; then
  list_add spectrolith yes "the spectrolith worker ($BINARY_FOLDER/ward-beck-spectrolith)"
fi
if [ "$PROFILE" = lab ] && tap_nvidia_missing; then
  list_add nvidia yes "Docker image of the NVIDIA NMOS controller (asks for your NGC key; Enter there skips it)"
fi
# CONDITIONING (XTM.WBSps.ca#200): the installer owns the two containers, and names the program that APPLY runs.
# Only for the profiles that open ports to the network (full, lab): the containers use the host's network. An update
# with the same profile keeps what is installed. Test hooks: TAP_TMPFILES=<folder> and TAP_MXL_DOMAINS=<folder> stand
# in for /etc/tmpfiles.d and /dev/shm/mxl.
CONDITIONING_FOLDER="$DATA_FOLDER/conditioning"
MOTION_FILE="$CONDITIONING_FOLDER/compose.gpu.yml"   # there = the line "motion" was chosen
MXL_DOMAINS="${TAP_MXL_DOMAINS:-/dev/shm/mxl}"
TMPFILES_RULE="${TAP_TMPFILES:-/etc/tmpfiles.d}/ward-beck-audio-tap-mxl.conf"
INSTALL_USER=$(id -un)
# Why: the module can be left out, before the question (--modules, tap.json) and after it (the module menu).
# conditioning_picked <JSON (JavaScript Object Notation) array of the chosen modules>
conditioning_picked() { tap_modules_processes "$1" | grep '^conditioning ' >/dev/null; }
# The service drop-in that tells the Tap the APPLY program and the folder of the MXL domains.
conditioning_drop_in() {
  printf '[Service]\nEnvironment="WBS_CONDITIONING_APPLY=%s"\nEnvironment="MXL_DOMAIN_DIRECTORY=%s"\n' \
    "$CONDITIONING_FOLDER/apply.sh" "$MXL_DOMAINS"
}
conditioning_in_docker_group() {
  case " $(id -nG "$INSTALL_USER" 2>/dev/null) " in *" docker "*) return 0 ;; *) return 1 ;; esac
}
# Why: a new group counts only after the next login, so until then Docker is reached as the administrator.
conditioning_compose() {
  local compose=(docker compose --project-directory "$CONDITIONING_FOLDER" -f "$CONDITIONING_FOLDER/compose.yml")
  [ ! -f "$MOTION_FILE" ] || compose+=(-f "$MOTION_FILE")
  if docker info >/dev/null 2>&1; then MXL_DOMAIN_DIRECTORY="$MXL_DOMAINS" "${compose[@]}" "$@"
  elif sudo -n true 2>/dev/null || [ -t 0 ]; then sudo env MXL_DOMAIN_DIRECTORY="$MXL_DOMAINS" "${compose[@]}" "$@"
  else return 1; fi
}
if [ -f "$HERE/conditioning/compose.yml" ] && command -v docker >/dev/null && docker compose version >/dev/null 2>&1 \
   && conditioning_picked "${MODULES_JSON:-$MODULES_NOW}"; then
  if [ "$PROFILE" = full ] || [ "$PROFILE" = lab ] || [[ "$LIST_WITH" == *" conditioning "* ]] \
     || { [ -d "$CONDITIONING_FOLDER" ] && [ "$PROFILE" = "$PROFILE_NOW" ]; }; then
    CONDITIONING_TEXT="CONDITIONING: the colour corrector and frame rate converter in Docker (images from ghcr.io, on this computer's network), so that APPLY on the console restarts them"
    conditioning_in_docker_group || CONDITIONING_TEXT="$CONDITIONING_TEXT; adds you to the group docker, which gives the rights of root (sudo usermod -aG docker $INSTALL_USER)"
    list_add conditioning yes "$CONDITIONING_TEXT"
  fi
fi
# MOTION of the frame rate converter on a GPU (XTM.WBSps.ca#388): opt-in, and only on a GPU the converter has code for,
# because it stops on an older one.
MOTION_REFUSED=""
if ! list_on conditioning; then
  MOTION_REFUSED="it needs the line conditioning (Docker Compose, the module, and the profile full or lab or --with conditioning)"
else
  # shellcheck source-path=SCRIPTDIR
  # shellcheck source=conditioning/gpu.sh
  . "$HERE/conditioning/gpu.sh"
  if converter_gpu_choose; then
    list_add motion "$([ -f "$MOTION_FILE" ] && echo yes || echo no)" "FRAME RATE MOTION: gives the frame rate converter in Docker the GPU $CONVERTER_GPU_NAME, through the NVIDIA Container Toolkit; without it MOTION blends"
  else
    MOTION_REFUSED=$CONVERTER_GPU_REASON
  fi
fi
if [ -n "$MOTION_REFUSED" ]; then
  if [[ "$LIST_WITH" == *" motion "* ]]; then
    echo "✘ --with motion: $MOTION_REFUSED. Nothing was installed." >&2; exit 2
  elif list_on conditioning && [ -f "$MOTION_FILE" ]; then
    list_always "the frame rate converter without the GPU it had, so MOTION blends: $MOTION_REFUSED"
  elif list_on conditioning && command -v nvidia-smi >/dev/null; then
    echo "• FRAME RATE MOTION on the GPU is not offered: $MOTION_REFUSED"
  fi
fi
# chrony: the Timing tab's NTP (Network Time Protocol) tracking asks chronyc. It is the computer's clock service, not the Tap's: last on the
# list, on its own, ticked like the rest.
CHRONY_INSTALL="${PACKAGE_INSTALL:+$PACKAGE_INSTALL chrony}"
if command -v chronyc >/dev/null; then HAVE="$HAVE chrony"
elif [ -n "$CHRONY_INSTALL" ]; then list_add chrony yes "takes the place of the clock service here now, such as systemd-timesyncd (sudo $CHRONY_INSTALL)"; fi
[ -z "$HAVE" ] || echo "Already here, not touched:$HAVE"
list_ask "$YES" "$UPDATE" || exit 2
# A new install with a person at the terminal picks its modules; --yes and a script take every module
if [ -z "$MODULES_JSON" ] && [ "$UPDATE" = no ] && [ "$YES" = no ] && { [ -t 0 ] || [ "${WBS_INSTALL_TTY:-}" = 1 ]; }; then
  MODULES_JSON=$(tap_modules_ask)
fi
echo "--------------------------------------------------------------------"

# 3. The answer is given: from here on the script installs and writes.
if [ "$BUILD" = no ]; then
  echo "• Using the prebuilt $ARCH binary from this download"
else
  # the build packages (libudev-dev for the Stream Deck driver), installed when missing
  wbs_build_dependencies || exit 1
  if ! { [ -f "$ROOT/SUB MODULE - core/Cargo.toml" ] && [ -f "$ROOT/SUB MODULE - Generators/rust/Cargo.toml" ] && [ -f "$ROOT/SUB MODULE - PTP/SRC/Cargo.toml" ] && [ -f "$ROOT/SUB MODULE - Watermark/Cargo.toml" ] && [ -f "$ROOT/modules/SUB MODULE - COMS.WBSps.ca/SUB MODULE - Microcom-Simulator/rust/Cargo.toml" ]; }; then
    git -C "$ROOT" submodule update --init "SUB MODULE - core" "SUB MODULE - Generators" "SUB MODULE - PTP" "SUB MODULE - Watermark" modules
    git -C "$ROOT" submodule update --init --recursive "modules/SUB MODULE - COMS.WBSps.ca"
  fi
  cargo build --release --manifest-path "$ROOT/Cargo.toml"
  BINARY_SOURCE="$ROOT/target/release/ward-beck-audio-tap"
fi
tap_json_set "$TAP_JSON" left_out "\"$(list_left_out)\""
command -v pactl >/dev/null || echo "⚠ pactl not found: the Tap needs PipeWire (pipewire-pulse) or PulseAudio for its audio buses"

# ipMXL-67-30-gst (optional): GStreamer
# shellcheck disable=SC2086  # $GSTREAMER_INSTALL is a command line: split on purpose
if command -v gst-launch-1.0 >/dev/null; then
  echo "✔ GStreamer $(gst-launch-1.0 --version | sed -n 's/^GStreamer //p') found (ipMXL-67-30-gst)"
elif list_on gstreamer && { sudo -n $GSTREAMER_INSTALL >/dev/null 2>&1 || { [ -t 0 ] && sudo $GSTREAMER_INSTALL; }; }; then
  echo "✔ GStreamer installed (ipMXL-67-30-gst)"
else
  echo "• GStreamer not installed: the ipMXL-67-30-gst twins and the gst receivers stay off; the rest of the Tap works${GSTREAMER_INSTALL:+ (add it: sudo $GSTREAMER_INSTALL)}"
fi
# chrony (NTP (Network Time Protocol) tracking): only when chosen
# shellcheck disable=SC2086  # $CHRONY_INSTALL is a command line: split on purpose
if command -v chronyc >/dev/null; then
  echo "✔ chrony found ($(chronyc -v 2>/dev/null | head -1))"
elif ! list_on chrony; then
  echo "• chrony not installed: the clock service here stays as it is, and the Timing tab reads systemd-timesyncd (add chrony: install again with --with chrony)"
elif sudo -n $CHRONY_INSTALL >/dev/null 2>&1 || { [ -t 0 ] && sudo $CHRONY_INSTALL; }; then
  sudo -n systemctl enable --now chronyd 2>/dev/null || sudo -n systemctl enable --now chrony 2>/dev/null || true
  echo "✔ chrony installed (NTP tracking)"
else
  echo "• chrony not installed (no sudo): NTP tracking stays off (sudo $CHRONY_INSTALL)"
fi
mkdir -p "$BINARY_FOLDER"
# The old name (ward-beck-audio-tab, until 2026-12-13): stop and disable its service, move its drop-ins (site.conf,
# racks.conf) to the new unit's folder, remove its binary, unit and uninstaller. The new unit is enabled below.
if [ "$OLD_HERE" = yes ]; then
  systemctl --user stop "$OLD.service" 2>/dev/null || true
  systemctl --user disable "$OLD.service" 2>/dev/null || true
  if [ -d "$SERVICE_FOLDER/$OLD.service.d" ]; then
    mkdir -p "$DROP_IN_FOLDER"
    for drop_in_file in "$SERVICE_FOLDER/$OLD.service.d"/*.conf; do
      [ -e "$drop_in_file" ] || continue
      if [ -e "$DROP_IN_FOLDER/${drop_in_file##*/}" ]; then rm -f "$drop_in_file"; else mv "$drop_in_file" "$DROP_IN_FOLDER/"; fi
    done
    rm -rf "$SERVICE_FOLDER/$OLD.service.d"
  fi
  rm -f "$SERVICE_FOLDER/$OLD.service" "$BINARY_FOLDER/$OLD" "$BINARY_FOLDER/$OLD-uninstall"
  systemctl --user daemon-reload 2>/dev/null || true
  echo "✔ The old $OLD service moved to ward-beck-audio-tap (its drop-ins kept in $DROP_IN_FOLDER)"
fi
# A split Tap that runs (WBS_PROCESSES=racks) gets the new binary by a rolling upgrade: its supervisor replaces each
# process one at a time, then itself, and the port never closes (user, 2026-12-13: "when the installation of the new
# tap happens, each process should be replaced one at a time"; docs/PROCESSES.md). Otherwise the service stops now
# and starts again at the end.
TAP_PORT="${WBS_PORT:-8467}"
ROLL=0
# Only the service's own Tap rolls. A Tap started by hand on the port is replaced by the service at its restart below
# (host/src/instance.rs).
SERVICE_PROCESS=$(systemctl --user show -p MainPID --value ward-beck-audio-tap.service 2>/dev/null || true)
if command -v curl >/dev/null 2>&1 && [ -n "$SERVICE_PROCESS" ] && [ "$SERVICE_PROCESS" != 0 ]; then
  PROCESS_LIST=$(curl -s -m 3 "http://127.0.0.1:$TAP_PORT/api/processes" 2>/dev/null || true)
  if printf '%s' "$PROCESS_LIST" | grep -q '"mode": *"racks"' && printf '%s' "$PROCESS_LIST" | grep -qE "\"pid\": *$SERVICE_PROCESS([^0-9]|$)"; then
    ROLL=1
  fi
fi
# A new choice of modules starts and stops processes: a rolling upgrade keeps the old set, so the service restarts
if [ -n "$MODULES_JSON" ] && [ "$MODULES_JSON" != "$MODULES_NOW" ]; then ROLL=0; fi
# A new, changed or removed CONDITIONING drop-in too: a rolling upgrade runs the new binary with the old environment
CONDITIONING_WANTED=""
if list_on conditioning && conditioning_picked "${MODULES_JSON:-$MODULES_NOW}"; then CONDITIONING_WANTED=$(conditioning_drop_in); fi
if [ "$CONDITIONING_WANTED" != "$(cat "$DROP_IN_FOLDER/conditioning.conf" 2>/dev/null || true)" ]; then ROLL=0; fi
if [ "$ROLL" = 1 ]; then
  echo "• The split Tap runs: its processes get the new binary one at a time (no stop)"
else
  systemctl --user stop ward-beck-audio-tap.service 2>/dev/null || true
fi
# The new binary goes in beside the old one, gets its capabilities, then takes the name in one rename (a new file):
# a running process keeps its own, and the supervisor's watch never sees a binary without capabilities.
# Mode 0750, not 0755: the capabilities below belong to the file, so they go to whoever may run it (security audit L13).
# The binaries of earlier installs lose "other" too: the named links of running processes (ward-beck.processes, host/src/
# racks/supervisor.rs) still hold the old file and its capabilities after the rename.
for installed_binary in "$BINARY_FOLDER/ward-beck-audio-tap" "$BINARY_FOLDER/ward-beck.processes"/* "$BINARY_FOLDER/ward-beck-audio-tap.racks"/*; do
  [ ! -f "$installed_binary" ] || chmod 750 "$installed_binary" || echo "• Could not set mode 0750 on $installed_binary"
done
install -m 750 "$BINARY_SOURCE" "$BINARY_FOLDER/ward-beck-audio-tap.new"
install -m 755 "$HERE/uninstall.sh" "$BINARY_FOLDER/ward-beck-audio-tap-uninstall"
# The installed uninstaller has no port table beside it: its list of ports is written from the table now (Tap #91).
FIREWALL_PORT_LIST=$(tap_firewall_all | awk '$1 != "rtp" { printf " %s/%s", $2, $1 }')
sed -i "s|^FIREWALL_PORTS=.*|FIREWALL_PORTS=\"$FIREWALL_PORT_LIST\"|" "$BINARY_FOLDER/ward-beck-audio-tap-uninstall"
echo "✔ Uninstall later with:  ward-beck-audio-tap-uninstall"

# PTP (Precision Time Protocol) sniffer (apk-ptp): UDP 319/320 and gPTP raw Ethernet need two capabilities. The split
# Tap (WBS_PROCESSES=racks, docs/PROCESSES.md) starts its processes at process identifiers 444000 + the slot, which
# needs cap_checkpoint_restore (Linux 5.9+; without it the kernel picks the process identifiers). A new binary loses them, so grant them again on every install. Without a terminal
# to ask for the password, the Timing tab asks instead.
CAPS="cap_net_raw,cap_net_bind_service,cap_checkpoint_restore+ep"
CAPS_OLD="cap_net_raw,cap_net_bind_service+ep"
grant() { sudo -n setcap "$1" "$BINARY_FOLDER/ward-beck-audio-tap.new" 2>/dev/null || { [ -t 0 ] && sudo setcap "$1" "$BINARY_FOLDER/ward-beck-audio-tap.new"; }; }
if ! list_on caps; then
  echo "• PTP permission left out: the Tap does not hear PTP until the command on the Timing tab is run"
elif grant "$CAPS"; then
  echo "✔ PTP capabilities and the 444nnn PIDs granted"
elif grant "$CAPS_OLD"; then
  echo "✔ PTP capabilities granted (this kernel has no cap_checkpoint_restore: the kernel picks the PIDs)"
else
  echo "• PTP capabilities not granted (no sudo); the Timing tab will show the command"
fi
mv -f "$BINARY_FOLDER/ward-beck-audio-tap.new" "$BINARY_FOLDER/ward-beck-audio-tap"
echo "✔ Executable installed to: $BINARY_FOLDER/ward-beck-audio-tap"

# Real-time priority for the audio threads: the group membership, only when the line is on
REALTIME_ADDED=no
if list_on realtime; then
  if sudo -n usermod -aG "$REALTIME_GROUP" "$REALTIME_USER" 2>/dev/null || { [ -t 0 ] && sudo usermod -aG "$REALTIME_GROUP" "$REALTIME_USER"; }; then
    REALTIME_ADDED=yes
    echo "✔ Real-time priority: $REALTIME_USER is in the group $REALTIME_GROUP from the next login"
  else
    echo "• Real-time priority not set (no sudo): the audio can drop out on a busy computer (add it: sudo usermod -aG $REALTIME_GROUP $REALTIME_USER, then log out and in)"
  fi
elif realtime_missing; then
  echo "• Real-time priority left out: the audio can drop out on a busy computer (add it: install again with --with realtime)"
fi

# The ALSA (Advanced Linux Sound Architecture) card "wbs_tap" (REAPER in ALSA mode): brought up to date where ~/.asoundrc includes it.
if [ -f "$ALSA_FOLDER/wbs-tap.asoundrc" ] && [ -f "$HERE/alsa/wbs-tap.asoundrc" ]; then
  install -m 755 "$HERE/alsa/wbs-tap-card.sh" "$ALSA_FOLDER/wbs-tap-card.sh"
  install -m 644 "$HERE/alsa/wbs-tap.asoundrc" "$ALSA_FOLDER/wbs-tap.asoundrc"
  echo "✔ ALSA card wbs_tap: 16 channels into the MXL flow wbs-tap-card"
fi

# Stream Deck (CONTROL rack, PUSH TO STREAM DECK): the Tap opens the deck through hidraw. A udev rule for
# vendor 0fd9 (Elgato) lets the service user open it: the logged-in seat (uaccess) and the user's own group.
UDEV_GROUP="$(id -gn)"
UDEV_TEXT="# Ward-Beck Audio Tap: Stream Deck (vendor 0fd9) for the Tap's service user. Removed by ward-beck-audio-tap-uninstall.
SUBSYSTEM==\"hidraw\", ATTRS{idVendor}==\"0fd9\", MODE=\"0660\", GROUP=\"$UDEV_GROUP\", TAG+=\"uaccess\"
SUBSYSTEM==\"usb\", ATTRS{idVendor}==\"0fd9\", MODE=\"0660\", GROUP=\"$UDEV_GROUP\", TAG+=\"uaccess\""
udev_put() { printf '%s\n' "$UDEV_TEXT" | "$@" sh -c "cat > '$UDEV_RULE' && { udevadm control --reload-rules && udevadm trigger --attr-match=idVendor=0fd9; } >/dev/null 2>&1 || true"; }
if [ -d /etc/udev/rules.d ] && ! list_on udev; then
  if [ -e "$UDEV_RULE" ]; then echo "• Stream Deck rule left out: the one from an earlier install stays ($UDEV_RULE; the uninstaller removes it)"
  else echo "• Stream Deck rule left out: PUSH TO STREAM DECK cannot open the deck (add it: install again with --with udev)"; fi
elif [ -d /etc/udev/rules.d ] && { udev_put sudo -n 2>/dev/null || { [ -t 0 ] && udev_put sudo; }; }; then
  echo "✔ Stream Deck udev rule installed ($UDEV_RULE, group $UDEV_GROUP)"
else
  echo "• Stream Deck udev rule not installed (no sudo): PUSH TO STREAM DECK cannot open the deck"
fi

# SNMP, an install option (SNMP.WBSps.ca): "snmp" in tap.json
if list_on snmp; then SNMP_MODE=yes; else SNMP_MODE=no; fi
SNMP_ON=$([ "$SNMP_MODE" = yes ] && echo true || echo false)
tap_json_set "$TAP_JSON" snmp "$SNMP_ON"
[ "$SNMP_ON" = true ] && echo "✔ SNMP installed (UDP 161; the Discovery bay's SNMP tab)" || echo "• SNMP not installed (install again with --snmp to add it)"

# The spectrolith, an install option (apps/spectrolith, Tap #36): "spectrolith" in tap.json and its worker
# ward-beck-spectrolith beside the Tap (it links the GPU library, so it is its own binary: prebuilt in a download,
# else built from apps/spectrolith/worker). Ticked by default; a build that fails leaves it out, not the install.
if list_on spectrolith; then SPECTROLITH_MODE=yes; else SPECTROLITH_MODE=no; fi
if [ "$SPECTROLITH_MODE" = yes ]; then
  if [ -f "$HERE/ward-beck-spectrolith-$ARCH" ]; then
    install -m 755 "$HERE/ward-beck-spectrolith-$ARCH" "$BINARY_FOLDER/ward-beck-spectrolith"
  elif [ -f "$ROOT/apps/spectrolith/worker/Cargo.toml" ] && command -v cargo >/dev/null \
       && cargo build --release --manifest-path "$ROOT/apps/spectrolith/worker/Cargo.toml"; then
    install -m 755 "$ROOT/apps/spectrolith/worker/target/release/ward-beck-spectrolith" "$BINARY_FOLDER/ward-beck-spectrolith"
  else
    echo "⚠ the spectrolith worker is not in this download and cannot be built here: spectrolith not installed"
    SPECTROLITH_MODE=no
  fi
fi
SPECTROLITH_ON=$([ "$SPECTROLITH_MODE" = yes ] && echo true || echo false)
tap_json_set "$TAP_JSON" spectrolith "$SPECTROLITH_ON"
if [ "$SPECTROLITH_ON" = true ]; then
  echo "✔ Spectrolith installed ($("$BINARY_FOLDER/ward-beck-spectrolith" --probe 2>/dev/null || echo 'path unknown'); /api/spectrolith)"
else
  rm -f "$BINARY_FOLDER/ward-beck-spectrolith"
  echo "• Spectrolith not installed (install again with --spectrolith to add it)"
fi

# The profile in tap.json (TEST MODE starts off on a new install; an upgrade keeps what it was)
tap_json_set "$TAP_JSON" profile "\"$PROFILE\""
tap_json_set "$TAP_JSON" test_mode false keep
# The install choice: written only when one was made; an upgrade without one keeps what tap.json has
if [ -n "$MODULES_JSON" ]; then
  tap_json_set "$TAP_JSON" modules "$MODULES_JSON"
  MODULES_NOW=$MODULES_JSON
fi
if [ "$MODULES_NOW" = "[]" ]; then
  echo "✔ Modules: all"
else
  echo "✔ Modules: $MODULES_NOW (in $TAP_JSON; install again with --modules to change it)"
  tap_modules_needs "$MODULES_NOW"
  [ "$SNMP_ON" != true ] || tap_modules_warn "$MODULES_NOW" SNMP snmp
  [ "$SPECTROLITH_ON" != true ] || tap_modules_warn "$MODULES_NOW" "The spectrolith" spectrolith
  [ "$PROFILE" != lab ] || tap_modules_warn "$MODULES_NOW" "The lab profile" discovery is04 cbc
fi
echo "✔ Profile: $PROFILE (in $TAP_JSON; install again with --profile to change it and its firewall rules)"
if [ "$PROFILE" = lab ]; then
  if list_on nvidia && [ "$YES" = no ]; then tap_lab_check ask; else tap_lab_check; fi
fi

# Browsers: Chrome's Local Network Access blocks a public page (xtm.wbsps.ca, ward-beck.ca) from
# reaching the Tap on localhost until the user allows it. A browser policy allows the Ward-Beck
# sites up front (Chrome, Chromium, Brave, Edge read the JSON (JavaScript Object Notation) files of their managed
# policies folder in the system configuration folder).
BROWSER_POLICY_JSON='{ "LocalNetworkAccessAllowedForUrls": ["https://wbsps.ca", "https://www.wbsps.ca", "https://xtm.wbsps.ca", "https://ward-beck.ca", "https://www.ward-beck.ca", "https://ward-beck.com", "https://www.ward-beck.com", "https://mccurdyradio.com", "https://www.mccurdyradio.com", "https://mccurdyradio.ca", "https://www.mccurdyradio.ca", "https://mediaexchangelayer.com", "https://www.mediaexchangelayer.com", "https://leitchclocks.com", "https://www.leitchclocks.com", "https://leitchtechnology.com", "https://www.leitchtechnology.com", "https://leitchtechnology.ca", "https://www.leitchtechnology.ca"] }'
browser_policies_written=""
if list_on browsers; then
  for policy_folder in "${BROWSER_POLICY_FOLDERS[@]}"; do
    if printf '%s\n' "$BROWSER_POLICY_JSON" | { sudo -n sh -c "mkdir -p '$policy_folder' && cat > '$policy_folder/ward-beck-audio-tap.json'" 2>/dev/null \
         || { [ -t 0 ] && sudo sh -c "mkdir -p '$policy_folder' && cat > '$policy_folder/ward-beck-audio-tap.json'"; }; }; then
      browser_folder="${policy_folder%/policies/managed}"
      browser_policies_written="$browser_policies_written ${browser_folder##*/}"
    fi
  done
fi
if [ -n "$browser_policies_written" ]; then
  echo "✔ Browsers allow the Ward-Beck sites to reach the Tap (policy:$browser_policies_written; restart the browser)"
elif ! list_on browsers; then
  echo "• Browser policy left out: a browser asks once if a Ward-Beck site may reach this computer; choose Allow. A policy from an earlier install stays (the uninstaller removes it)"
else
  echo "• Browser policy not written (no sudo): Chrome asks once, choose Allow (or Site settings > Local network access)"
fi

# Firewall per profile (tap-profile.sh): the Tap's rules of every profile removed, then the profile's own opened.
# Only touches a firewall that is running.
if [ "$FIREWALL_KIND" = none ] || list_on firewall; then
  tap_firewall_apply "$PROFILE" "$SNMP_ON"
else
  echo "• Firewall ($FIREWALL_KIND) left as it is, rules of an earlier install too. The $PROFILE profile needs, in: ${FIREWALL_RULES:-nothing}"
fi

# The site (the XTM, "Tap with benefits"): copied beside as site.new, then swapped in, the one before kept as site.prev
remove_site() {
  rm -rf "$DATA_FOLDER/site" "$DATA_FOLDER/site.new" "$DATA_FOLDER/site.prev"
  rm -f "$DROP_IN_FOLDER/site.conf"
  rmdir "$DROP_IN_FOLDER" 2>/dev/null || true
}
if [ -f "$HERE/site/index.html" ] && ! list_on site; then SITE_MODE=no; fi
if [ "$SITE_MODE" = no ]; then
  if [ -d "$DATA_FOLDER/site" ]; then echo "✔ The XTM removed (left out)"
  else echo "• The XTM left out: use https://xtm.wbsps.ca, or install again with --site"; fi
  remove_site
elif [ -f "$HERE/site/index.html" ]; then
  mkdir -p "$DATA_FOLDER"
  rm -rf "$DATA_FOLDER/site.new"
  if command -v rsync >/dev/null; then rsync -a --delete "$HERE/site/" "$DATA_FOLDER/site.new/"; else cp -a "$HERE/site" "$DATA_FOLDER/site.new"; fi
  rm -rf "$DATA_FOLDER/site.prev"
  [ -d "$DATA_FOLDER/site" ] && mv "$DATA_FOLDER/site" "$DATA_FOLDER/site.prev"
  mv "$DATA_FOLDER/site.new" "$DATA_FOLDER/site"
  XTM_VERSION=$(sed -n 's/.*"xtm_version": *"\([^"]*\)".*/\1/p' "$DATA_FOLDER/site/site-version.json" 2>/dev/null || true)
  echo "✔ The XTM${XTM_VERSION:+ $XTM_VERSION} installed to: $DATA_FOLDER/site"
fi
SITE=""
[ -f "$DATA_FOLDER/site/index.html" ] && SITE="$DATA_FOLDER/site"

# The CBC (Canadian Broadcasting Corporation) test stack of the lab profile (lab/ in the package, Tap #11): the Tap's POWER and the lab supervision find
# it in the data folder. A clip fetched before stays.
if [ -f "$HERE/lab/docker-compose.mxl-demo.yml" ]; then
  mkdir -p "$DATA_FOLDER/lab"
  cp -a "$HERE/lab/." "$DATA_FOLDER/lab/"
  echo "✔ CBC test stack files installed to: $DATA_FOLDER/lab"
fi

# CONDITIONING: the compose file and the APPLY program beside each other in the data folder (the .env file that APPLY
# writes there stays over an update). Left out (the list, the modules, the profile): an earlier one is removed.
CONDITIONING=no
if list_on conditioning && conditioning_picked "$MODULES_NOW"; then
  CONDITIONING=yes
  mkdir -p "$CONDITIONING_FOLDER"
  install -m 644 "$HERE/conditioning/compose.yml" "$CONDITIONING_FOLDER/compose.yml"
  install -m 755 "$HERE/conditioning/apply.sh" "$CONDITIONING_FOLDER/apply.sh"
  if list_on motion; then
    sed "s/CHOSEN_BY_THE_INSTALLER\"/$CONVERTER_GPU_IDENTIFIER\"/" "$HERE/conditioning/compose.gpu.yml" > "$MOTION_FILE"
  else
    rm -f "$MOTION_FILE"
  fi
elif [ -d "$CONDITIONING_FOLDER" ]; then
  if conditioning_compose down >/dev/null 2>&1; then
    rm -rf "$CONDITIONING_FOLDER"
    echo "• CONDITIONING containers removed (left out). Their settings volumes stay; to remove them: sudo docker volume rm conditioning_color-corrector-state conditioning_frame-rate-converter-state"
    if [ -e "$TMPFILES_RULE" ] && ! { sudo -n rm -f "$TMPFILES_RULE" 2>/dev/null || { [ -t 0 ] && sudo rm -f "$TMPFILES_RULE"; }; }; then
      echo "• $TMPFILES_RULE stays (no sudo): sudo rm $TMPFILES_RULE"
    fi
    if conditioning_in_docker_group; then
      echo "• Kept: you are in the group docker (the rights of root; other programs use it too). To leave it: sudo gpasswd -d $INSTALL_USER docker, then log out and in"
    fi
  else
    echo "• CONDITIONING left out, but its containers could not be stopped: sudo docker compose --project-directory $CONDITIONING_FOLDER down"
  fi
  rm -f "$DROP_IN_FOLDER/conditioning.conf"
fi

# 4. Install systemd user service
mkdir -p "$SERVICE_FOLDER"
cp "$HERE/ward-beck-audio-tap.service" "$SERVICE_FOLDER/ward-beck-audio-tap.service"
if [ -n "$SITE" ]; then
  mkdir -p "$DROP_IN_FOLDER"
  printf '[Service]\nEnvironment=WBS_SITE=%%h/.local/share/ward-beck-audio-tap/site\n' > "$DROP_IN_FOLDER/site.conf"
  [ "$DATA_FOLDER" = "$HOME/.local/share/ward-beck-audio-tap" ] || printf '[Service]\nEnvironment=WBS_SITE=%s\n' "$SITE" > "$DROP_IN_FOLDER/site.conf"
fi
if [ "$CONDITIONING" = yes ]; then
  mkdir -p "$DROP_IN_FOLDER"
  conditioning_drop_in > "$DROP_IN_FOLDER/conditioning.conf"
fi
systemctl --user daemon-reload
echo "✔ User service installed: $SERVICE_FOLDER/ward-beck-audio-tap.service${SITE:+ (with the XTM: $DROP_IN_FOLDER/site.conf)}"

# 4b. The XTM audio bridge (pw-loopback: the desktop's sound as a capture source the XTM page can open without a
#     sharing banner). Installed at the lowest priority, passive, no reconnect: it can never become the default input
#     (a stalled bridge as the default hung every app recording from the default, REAPER included, 2026-12-11).
if command -v pw-loopback >/dev/null 2>&1 && ! list_on bridge; then
  if [ -f "$SERVICE_FOLDER/xtm-audio-bridge.service" ]; then
    systemctl --user disable --now xtm-audio-bridge.service >/dev/null 2>&1 || true
    rm -f "$SERVICE_FOLDER/xtm-audio-bridge.service"
    systemctl --user daemon-reload
  fi
  echo "• XTM audio bridge left out: the XTM page asks to share the screen's sound instead; the Tap's own meters work (add it: install again with --with bridge)"
elif command -v pw-loopback >/dev/null 2>&1; then
  cp "$HERE/xtm-audio-bridge.service" "$SERVICE_FOLDER/xtm-audio-bridge.service"
  systemctl --user daemon-reload
  systemctl --user enable xtm-audio-bridge.service >/dev/null 2>&1 || true
  systemctl --user restart xtm-audio-bridge.service || true
  echo "✔ XTM audio bridge installed (XTM_Audio_Source, never the default input)"
else
  echo "  (no pw-loopback: the XTM audio bridge is left out; PipeWire provides it)"
fi

# 4b2. CONDITIONING: Docker for the Tap's user, the folder of the MXL (Media eXchange Layer) domains, the containers.
if [ "$CONDITIONING" = yes ]; then
  if ! conditioning_in_docker_group; then
    if { [[ "$LIST_WITH" == *" conditioning "* ]] || { [ "$YES" = no ] && { [ -t 0 ] || [ "${WBS_INSTALL_TTY:-}" = 1 ]; }; }; } \
       && { sudo -n usermod -aG docker "$INSTALL_USER" 2>/dev/null || { [ -t 0 ] && sudo usermod -aG docker "$INSTALL_USER"; }; }; then
      echo "✔ $INSTALL_USER is in the group docker (the rights of root): APPLY works after you log out and in"
    else
      echo "• $INSTALL_USER is not in the group docker: APPLY cannot restart the containers (sudo usermod -aG docker $INSTALL_USER, or install again with --with conditioning)"
    fi
  fi
  # /dev/shm is empty after a start of the computer. Why the rule: Docker would make the missing folder as root when it
  # starts the containers, and the Tap could not write its flows there.
  mkdir -p "$MXL_DOMAINS" 2>/dev/null || true
  TMPFILES_TEXT="# Ward-Beck Audio Tap: the MXL domains, made before Docker starts. Removed by ward-beck-audio-tap-uninstall.
d $MXL_DOMAINS 0755 $INSTALL_USER $(id -gn) -"
  tmpfiles_put() { printf '%s\n' "$TMPFILES_TEXT" | "$@" sh -c "cat > '$TMPFILES_RULE'"; }
  if ! { tmpfiles_put sudo -n 2>/dev/null || { [ -t 0 ] && tmpfiles_put sudo; }; }; then
    echo "• $TMPFILES_RULE not written (no sudo): after a start of the computer $MXL_DOMAINS can belong to root"
  fi
  [ "$(id -u)" = 1000 ] || echo "⚠ CONDITIONING: the containers write $MXL_DOMAINS as user 1000 and you are user $(id -u): they cannot write there (the Tap keeps the folder writable by you only)"
  CONDITIONING_STARTED="✔ CONDITIONING: colour corrector and frame rate converter started ($CONDITIONING_FOLDER)"
  if conditioning_compose up -d; then
    echo "$CONDITIONING_STARTED"
    [ ! -f "$MOTION_FILE" ] || echo "✔ FRAME RATE MOTION: the converter has the GPU $CONVERTER_GPU_NAME"
  # Why: a GPU that Docker cannot give (a driver older than the image asks for, Docker not restarted after the toolkit)
  # must not leave the converter stopped: it starts again without one, and blends.
  elif [ -f "$MOTION_FILE" ] && mv "$MOTION_FILE" "$MOTION_FILE.refused" && conditioning_compose up -d; then
    rm -f "$MOTION_FILE.refused"
    echo "$CONDITIONING_STARTED"
    echo "⚠ FRAME RATE MOTION: Docker did not start the converter with the GPU $CONVERTER_GPU_NAME (its message is above), so it runs without one and blends. Update the NVIDIA driver or restart Docker (sudo systemctl restart docker), then install again with --with motion"
  else
    [ ! -f "$MOTION_FILE.refused" ] || mv "$MOTION_FILE.refused" "$MOTION_FILE"
    CONDITIONING_FILES="-f $CONDITIONING_FOLDER/compose.yml"
    [ ! -f "$MOTION_FILE" ] || CONDITIONING_FILES="$CONDITIONING_FILES -f $MOTION_FILE"
    echo "• CONDITIONING containers not started (start them: sudo docker compose --project-directory $CONDITIONING_FOLDER $CONDITIONING_FILES up -d)"
  fi
fi

# 4c. The OBS Studio plugin. Why the new name first, then the rename: an OBS that runs keeps the old file open.
#     A failure here never stops the Tap's install.
if list_on obs; then
  if [ "$BUILD" = yes ]; then
    OBS_SHARED_OBJECT="$ROOT/SUB MODULE - OBS/target/release/libwbs_tap.so"
    { [ -f "$ROOT/SUB MODULE - OBS/Cargo.toml" ] || git -C "$ROOT" submodule update --init "SUB MODULE - OBS"; } \
      && cargo build --release --manifest-path "$ROOT/SUB MODULE - OBS/Cargo.toml" --target-dir "$ROOT/SUB MODULE - OBS/target" -p wbs-obs || OBS_SHARED_OBJECT=""
  fi
  if [ -n "$OBS_SHARED_OBJECT" ] && mkdir -p "$OBS_PLUGIN/bin/64bit" && cp "$OBS_SHARED_OBJECT" "$OBS_PLUGIN/bin/64bit/wbs-tap.so.new" \
    && mv -f "$OBS_PLUGIN/bin/64bit/wbs-tap.so.new" "$OBS_PLUGIN/bin/64bit/wbs-tap.so"; then
    echo "✔ OBS plugin installed: in OBS, Sources > + > WBS TAP (start OBS again if it runs)"
  else
    echo "• OBS plugin not installed; the Tap works without it"
  fi
elif [ -d "$OBS_PLUGIN" ] && [[ " $(list_left_out) " == *" obs "* ]]; then
  rm -rf "$OBS_PLUGIN"
  echo "• OBS plugin left out (add it: install again with --with obs)"
fi
# The default input back on a real one if the bridge, or one of the Tap's own monitors, holds it (after the bridge's
# restart has settled: the session manager falls back to its remembered choices for a moment).
if command -v pactl >/dev/null 2>&1; then
  sleep 2
  DEFAULT_SOURCE=$(pactl get-default-source 2>/dev/null || true)
  case "$DEFAULT_SOURCE" in
    XTM_Audio_Source|XTM_Audio_Bridge*|wbs_*)
      REAL_SOURCE=$(pactl list short sources 2>/dev/null | awk '{print $2}' | grep -v -E '\.monitor$|^XTM_|^wbs_' | head -1 || true)
      # no microphone or interface plugged in: a sound card's own monitor (hardware, never stalls), never the bridge
      [ -n "$REAL_SOURCE" ] || REAL_SOURCE=$(pactl list short sources 2>/dev/null | awk '{print $2}' | grep -E '^alsa_output\..*\.monitor$' | head -1 || true)
      if [ -n "$REAL_SOURCE" ]; then
        pactl set-default-source "$REAL_SOURCE" && echo "✔ Default input: $REAL_SOURCE (was $DEFAULT_SOURCE)"
      else
        echo "  The default input is $DEFAULT_SOURCE and no microphone or interface was found: pick one in the sound settings"
      fi
      ;;
  esac
fi

# 4c2. The AES70 controller (ward-beck-aes70, on libaes70.NET; modules/AES70.WBSps.ca). A download carries it built in
#      aes70/; a source install builds it when the .NET SDK (Software Development Kit) is here. A failure never stops
#      the Tap's install: the Tap's own AES70 device needs none of this.
AES70_FOLDER="$HOME/.local/share/ward-beck/aes70"
AES70_SOURCE="$ROOT/modules/AES70.WBSps.ca"
AES70_READY=no
if command -v dotnet >/dev/null 2>&1; then
  if [ -f "$HERE/aes70/ward-beck-aes70.dll" ]; then
    mkdir -p "$AES70_FOLDER" && cp "$HERE/aes70/"* "$AES70_FOLDER/" && AES70_READY=yes
  elif [ -f "$AES70_SOURCE/controller/AES70-Controller.csproj" ]; then
    { [ -f "$AES70_SOURCE/SUB MODULE - libaes70.NET/libaes70.csproj" ] || git -C "$AES70_SOURCE" submodule update --init "SUB MODULE - libaes70.NET"; } \
      && dotnet publish "$AES70_SOURCE/controller" -c Release -o "$AES70_FOLDER" >/dev/null && AES70_READY=yes
  fi
fi
if [ "$AES70_READY" = yes ]; then
  printf '#!/bin/sh\nexec dotnet "%s/ward-beck-aes70.dll" "$@"\n' "$AES70_FOLDER" > "$BINARY_FOLDER/ward-beck-aes70"
  chmod 755 "$BINARY_FOLDER/ward-beck-aes70"
  echo "✔ AES70 controller installed: ward-beck-aes70 HOST PORT list"
else
  echo "• AES70 controller not installed (it needs the .NET SDK or runtime); the Tap's AES70 device works without it"
fi

# 4d. The text screen's launcher: a WARD-BECK TAP icon in the application menu and the dock (it opens `ward-beck-audio-tap --tui` in a terminal)
APPLICATION_FOLDER="$HOME/.local/share/applications"
ICON_FOLDER="$HOME/.local/share/icons/hicolor/scalable/apps"
mkdir -p "$APPLICATION_FOLDER" "$ICON_FOLDER"
if [ -f "$HERE/ward-beck-tap.svg" ]; then cp "$HERE/ward-beck-tap.svg" "$ICON_FOLDER/ward-beck-tap.svg"; fi
cat > "$APPLICATION_FOLDER/ward-beck-tap.desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=WARD-BECK TAP
Comment=The Tap's text screen: cores, plugins, errors, and the sites
Exec=$BINARY_FOLDER/ward-beck-audio-tap --tui
Icon=ward-beck-tap
Terminal=true
Categories=AudioVideo;Audio;Monitor;
DESKTOP

# 5. Enable and start service
systemctl --user enable ward-beck-audio-tap.service
if [ "$ROLL" = 1 ] && curl -s -m 5 -X POST "http://127.0.0.1:$TAP_PORT/api/processes/upgrade" 2>/dev/null | grep -q '"started": *true'; then
  echo "• Rolling upgrade: one process at a time (the log says each step; /api/processes shows the roll)"
  for _ in $(seq 1 300); do
    sleep 2
    STATE=$(curl -s -m 5 "http://127.0.0.1:$TAP_PORT/api/processes" 2>/dev/null | grep -o '"state": *"[^"]*"' | head -1 | sed 's/.*: *"//; s/"$//')
    case "$STATE" in
      done*) echo "✔ Rolling upgrade $STATE"; break ;;
      failed*) echo "✖ Rolling upgrade $STATE: restarting the service"; systemctl --user restart ward-beck-audio-tap.service; break ;;
    esac
  done
else
  systemctl --user restart ward-beck-audio-tap.service
  echo "✔ Service enabled and started via systemctl --user"
fi

echo ""
if [ -n "$SITE" ]; then
  echo "Installed: the Tap with the XTM. Open http://localhost:8467/ (works offline; the Tap's page: http://localhost:8467/tap)"
  if [ -t 1 ]; then xdg-open "http://localhost:8467/" >/dev/null 2>&1 & fi
else
  echo "Installed: the Tap only. Open https://ward-beck.ca or https://xtm.wbsps.ca"
fi
echo "Ward-Beck Audio Tap is now active at: http://127.0.0.1:8467"
if [ "$REALTIME_ADDED" = yes ]; then
  echo "Log out and log in again (or restart the computer): the real-time priority for the audio starts to work then."
fi
# The Companion plugins (apps/x-companions), optional: captured from Bitfocus, with their credits
if [ "$COMPANIONS" = yes ]; then
  if [ -f "$HERE/capture-companions.sh" ]; then CAPTURE="$HERE/capture-companions.sh"; else CAPTURE="$HERE/../apps/x-companions/capture-companions.sh"; fi
  bash "$CAPTURE" "$DATA_FOLDER/companions" || echo "⚠ Not every Companion plugin was captured (run install again with --companions)"
fi
echo "To view service logs: journalctl --user -u ward-beck-audio-tap.service -f"
echo "Log file:             ~/.local/state/ward-beck-audio-tap/tap.log  (diagnostics: http://127.0.0.1:8467/api/diagnostics)"
echo "===================================================================="
