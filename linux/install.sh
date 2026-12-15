#!/usr/bin/env bash
# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
# Installer for Ward-Beck Audio Tap daemon & systemd user service.
#
#   bash install.sh             the Tap; with the XTM too when this download has site/ beside it (the -site package)
#   bash install.sh --site      the Tap with the XTM ("Tap with benefits": http://localhost:8467/ is the XTM, offline)
#   bash install.sh --no-site   the Tap only (a site installed before is removed)
#   bash install.sh --snmp      with SNMP (MIB receivers, and an agent on UDP 161 sending the IS-12 tree and tallies)
#   bash install.sh --no-snmp   without it (a new install asks; an upgrade keeps the choice)
#   bash install.sh --spectrolith     with the spectrolith (BS.1770 meters + spectra of every MXL flow, its worker on
#                                     the GPU; docs/GPU.md §5.6)
#   bash install.sh --no-spectrolith  without it (off unless asked; an upgrade keeps the choice)
#   bash install.sh --profile listen|local|full|lab
#                               what the Tap may do on the network, and the firewall rules that go with it
#                               (docs/INSTALL-PROFILES.md §2, table in tap-profile.sh). A new install asks with a menu
#                               (no default); without a terminal --profile is required (exit 2). An upgrade keeps the
#                               profile in tap.json unless --profile is given.
#
# The site goes to ~/.local/share/ward-beck-audio-tap/site (the binary's ~/.local/bin is no place for it; the Tap
# looks there, and the service's drop-in names it with WBS_SITE). Installing the plain package over a with-site
# install keeps the site unless --no-site is given.

set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"   # linux/ in the repo, or the unpacked download
ROOT="$(cd "$HERE/.." && pwd)"
BIN_DIR="$HOME/.local/bin"
SERVICE_DIR="$HOME/.config/systemd/user"
DATA_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/ward-beck-audio-tap"
DROPIN_DIR="$SERVICE_DIR/ward-beck-audio-tap.service.d"

SITE_MODE=auto
SNMP_MODE=auto
SPECTRO_MODE=auto
PROFILE_FLAG=""
while [ $# -gt 0 ]; do
  case "$1" in
    --site) SITE_MODE=yes ;;
    --no-site) SITE_MODE=no ;;
    --snmp) SNMP_MODE=yes ;;
    --no-snmp) SNMP_MODE=no ;;
    --spectrolith) SPECTRO_MODE=yes ;;
    --no-spectrolith) SPECTRO_MODE=no ;;
    --profile) PROFILE_FLAG="${2:-}"; [ -n "$PROFILE_FLAG" ] || { echo "✘ --profile needs listen, local, full or lab"; exit 2; }; shift ;;
    --profile=*) PROFILE_FLAG="${1#--profile=}" ;;
    -h|--help) sed -n '3,23p' "$0"; exit 0 ;;
    *) echo "✘ unknown option: $1 (--site, --no-site, --snmp, --no-snmp, --spectrolith, --no-spectrolith, --profile)"; exit 1 ;;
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
PROFILE=$(tap_profile_choose "$PROFILE_FLAG" "$(tap_profile_read "$TAP_JSON")" yes) || exit 2

echo "===================================================================="
echo " Installing Ward-Beck Audio Tap"
echo "===================================================================="

# 1. The executable: the prebuilt one for this CPU from a release download, else built
#    from the source (Rust workspace: host/, plugin/, apps/, utils/; needs cargo: https://rustup.rs).
case "$(uname -m)" in
  x86_64|amd64) ARCH=x86_64 ;;
  aarch64|arm64) ARCH=arm64 ;;
  *) ARCH="$(uname -m)" ;;
esac
if [ -f "$HERE/ward-beck-audio-tap-$ARCH" ]; then
  BIN_SRC="$HERE/ward-beck-audio-tap-$ARCH"
  echo "• Using the prebuilt $ARCH binary from this download"
elif [ -f "$ROOT/host/Cargo.toml" ]; then
  command -v cargo >/dev/null || { echo "✘ cargo not found. Install Rust first: https://rustup.rs"; exit 1; }
  # the build packages (libudev-dev for the Stream Deck driver), installed when missing
  # shellcheck source-path=SCRIPTDIR
  # shellcheck source=build-deps.sh
  . "$HERE/build-deps.sh"
  wbs_build_deps || exit 1
  if ! { [ -f "$ROOT/Generators/rust/Cargo.toml" ] && [ -f "$ROOT/PTP/SRC/Cargo.toml" ] && [ -f "$ROOT/Watermark/Cargo.toml" ] && [ -f "$ROOT/modules/COMS.WBSps.ca/rust/Cargo.toml" ]; }; then
    git -C "$ROOT" submodule update --init Generators PTP Watermark modules
  fi
  cargo build --release --manifest-path "$ROOT/Cargo.toml"
  BIN_SRC="$ROOT/target/release/ward-beck-audio-tap"
else
  echo "✘ No prebuilt binary for $ARCH in this download (have: $(cd "$HERE" && printf '%s ' ward-beck-audio-tap-*))"; exit 1
fi
command -v pactl >/dev/null || echo "⚠ pactl not found: the Tap needs PipeWire (pipewire-pulse) or PulseAudio for its audio buses"

# ipMXL-67-30-gst (optional): GStreamer runs the twin transmitters (.101 …) and the gst
# receivers. Without it the Tap runs as before and GET /api/ipmxl says how to add it.
if command -v gst-launch-1.0 >/dev/null; then
  echo "✔ GStreamer $(gst-launch-1.0 --version | sed -n 's/^GStreamer //p') found (ipMXL-67-30-gst)"
else
  if command -v apt-get >/dev/null; then GST="apt-get install -y gstreamer1.0-tools gstreamer1.0-plugins-base gstreamer1.0-plugins-good"
  elif command -v dnf >/dev/null; then GST="dnf install -y gstreamer1 gstreamer1-plugins-base gstreamer1-plugins-good"
  elif command -v pacman >/dev/null; then GST="pacman -S --noconfirm gstreamer gst-plugins-base gst-plugins-good"
  else GST=""; fi
  # shellcheck disable=SC2086  # $GST is a command line: split on purpose
  if [ -n "$GST" ] && { sudo -n $GST >/dev/null 2>&1 || { [ -t 0 ] && sudo $GST; }; }; then
    echo "✔ GStreamer installed (ipMXL-67-30-gst)"
  else
    echo "• GStreamer not installed: the ipMXL-67-30-gst twins wait for it${GST:+ (sudo $GST)}"
  fi
fi
# chrony: the Timing tab's NTP tracking and the clock features ask chronyc (chronyc -c tracking); without it they
# stay off. On Debian / Ubuntu it takes the place of systemd-timesyncd as the clock's NTP client.
if command -v chronyc >/dev/null; then
  echo "✔ chrony found ($(chronyc -v 2>/dev/null | head -1))"
else
  if command -v apt-get >/dev/null; then CHR="apt-get install -y chrony"
  elif command -v dnf >/dev/null; then CHR="dnf install -y chrony"
  elif command -v pacman >/dev/null; then CHR="pacman -S --noconfirm chrony"
  else CHR=""; fi
  # shellcheck disable=SC2086  # $CHR is a command line: split on purpose
  if [ -n "$CHR" ] && { sudo -n $CHR >/dev/null 2>&1 || { [ -t 0 ] && sudo $CHR; }; }; then
    sudo -n systemctl enable --now chronyd 2>/dev/null || sudo -n systemctl enable --now chrony 2>/dev/null || true
    echo "✔ chrony installed (NTP tracking)"
  else
    echo "• chrony not installed: NTP tracking stays off${CHR:+ (sudo $CHR)}"
  fi
fi
mkdir -p "$BIN_DIR"
# The old name (ward-beck-audio-tab, until 2026-12-13): stop and disable its service, move its drop-ins (site.conf,
# racks.conf) to the new unit's folder, remove its binary, unit and uninstaller. The new unit is enabled below.
OLD=ward-beck-audio-tab
if [ -e "$SERVICE_DIR/$OLD.service" ] || [ -e "$BIN_DIR/$OLD" ] || [ -d "$SERVICE_DIR/$OLD.service.d" ]; then
  systemctl --user stop "$OLD.service" 2>/dev/null || true
  systemctl --user disable "$OLD.service" 2>/dev/null || true
  if [ -d "$SERVICE_DIR/$OLD.service.d" ]; then
    mkdir -p "$DROPIN_DIR"
    for f in "$SERVICE_DIR/$OLD.service.d"/*.conf; do
      [ -e "$f" ] || continue
      if [ -e "$DROPIN_DIR/${f##*/}" ]; then rm -f "$f"; else mv "$f" "$DROPIN_DIR/"; fi
    done
    rm -rf "$SERVICE_DIR/$OLD.service.d"
  fi
  rm -f "$SERVICE_DIR/$OLD.service" "$BIN_DIR/$OLD" "$BIN_DIR/$OLD-uninstall"
  systemctl --user daemon-reload 2>/dev/null || true
  echo "✔ The old $OLD service moved to ward-beck-audio-tap (its drop-ins kept in $DROPIN_DIR)"
fi
# A split Tap that runs (WBS_PROCESSES=racks) gets the new binary by a rolling upgrade: its supervisor replaces each
# process one at a time, then itself, and the port never closes (user, 2026-12-13: "when the installation of the new
# tap happens, each process should be replaced one at a time"; docs/PROCESSES.md). Otherwise the service stops now
# and starts again at the end.
TAP_PORT="${WBS_PORT:-8467}"
ROLL=0
if command -v curl >/dev/null 2>&1 && curl -s -m 3 "http://127.0.0.1:$TAP_PORT/api/processes" 2>/dev/null | grep -q '"mode": *"racks"'; then
  ROLL=1
  echo "• The split Tap runs: its processes get the new binary one at a time (no stop)"
else
  systemctl --user stop ward-beck-audio-tap.service 2>/dev/null || true
fi
# The new binary goes in beside the old one, gets its capabilities, then takes the name in one rename (a new file):
# a running process keeps its own, and the supervisor's watch never sees a binary without capabilities.
install -m 755 "$BIN_SRC" "$BIN_DIR/ward-beck-audio-tap.new"
install -m 755 "$HERE/uninstall.sh" "$BIN_DIR/ward-beck-audio-tap-uninstall"
echo "✔ Uninstall later with:  ward-beck-audio-tap-uninstall"

# PTP sniffer (apk-ptp): UDP 319/320 and gPTP raw Ethernet need two capabilities. The split Tap (WBS_PROCESSES=racks,
# docs/PROCESSES.md) starts its processes at PIDs 444000 + n, which needs cap_checkpoint_restore (Linux 5.9+; without
# it the kernel picks the PIDs). A new binary loses them, so grant them again on every install. Without a terminal
# to ask for the password, the Timing tab asks instead.
CAPS="cap_net_raw,cap_net_bind_service,cap_checkpoint_restore+ep"
CAPS_OLD="cap_net_raw,cap_net_bind_service+ep"
grant() { sudo -n setcap "$1" "$BIN_DIR/ward-beck-audio-tap.new" 2>/dev/null || { [ -t 0 ] && sudo setcap "$1" "$BIN_DIR/ward-beck-audio-tap.new"; }; }
if grant "$CAPS"; then
  echo "✔ PTP capabilities and the 444nnn PIDs granted"
elif grant "$CAPS_OLD"; then
  echo "✔ PTP capabilities granted (this kernel has no cap_checkpoint_restore: the kernel picks the PIDs)"
else
  echo "• PTP capabilities not granted (no sudo); the Timing tab will show the command"
fi
mv -f "$BIN_DIR/ward-beck-audio-tap.new" "$BIN_DIR/ward-beck-audio-tap"
echo "✔ Executable installed to: $BIN_DIR/ward-beck-audio-tap"

# The ALSA card "wbs_tap" (REAPER in ALSA mode): brought up to date where ~/.asoundrc includes it.
ALSA_DIR="$HOME/.config/ward-beck"
if [ -f "$ALSA_DIR/wbs-tap.asoundrc" ] && [ -f "$HERE/alsa/wbs-tap.asoundrc" ]; then
  install -m 755 "$HERE/alsa/wbs-tap-card.sh" "$ALSA_DIR/wbs-tap-card.sh"
  install -m 644 "$HERE/alsa/wbs-tap.asoundrc" "$ALSA_DIR/wbs-tap.asoundrc"
  echo "✔ ALSA card wbs_tap: 16 channels into the MXL flow wbs-tap-card"
fi

# Stream Deck (CONTROL rack, PUSH TO STREAM DECK): the Tap opens the deck through hidraw. A udev rule for
# vendor 0fd9 (Elgato) lets the service user open it: the logged-in seat (uaccess) and the user's own group.
UDEV_RULE=/etc/udev/rules.d/70-ward-beck-streamdeck.rules
UDEV_GROUP="$(id -gn)"
UDEV_TEXT="# Ward-Beck Audio Tap: Stream Deck (vendor 0fd9) for the Tap's service user. Removed by ward-beck-audio-tap-uninstall.
SUBSYSTEM==\"hidraw\", ATTRS{idVendor}==\"0fd9\", MODE=\"0660\", GROUP=\"$UDEV_GROUP\", TAG+=\"uaccess\"
SUBSYSTEM==\"usb\", ATTRS{idVendor}==\"0fd9\", MODE=\"0660\", GROUP=\"$UDEV_GROUP\", TAG+=\"uaccess\""
udev_put() { printf '%s\n' "$UDEV_TEXT" | "$@" sh -c "cat > '$UDEV_RULE' && { udevadm control --reload-rules && udevadm trigger --attr-match=idVendor=0fd9; } >/dev/null 2>&1 || true"; }
if [ -d /etc/udev/rules.d ] && { udev_put sudo -n 2>/dev/null || { [ -t 0 ] && udev_put sudo; }; }; then
  echo "✔ Stream Deck udev rule installed ($UDEV_RULE, group $UDEV_GROUP)"
else
  echo "• Stream Deck udev rule not installed (no sudo): PUSH TO STREAM DECK cannot open the deck"
fi

# SNMP, an install option (SNMP.WBSps.ca): "snmp" in tap.json. A new install asks (no terminal: off); an upgrade
# keeps what tap.json says unless --snmp / --no-snmp is given.
SNMP_NOW=$(sed -n 's/.*"snmp": *\(true\|false\).*/\1/p' "$TAP_JSON" 2>/dev/null | head -1 || true)
if [ "$SNMP_MODE" = auto ]; then
  if [ -n "$SNMP_NOW" ]; then
    SNMP_MODE=$([ "$SNMP_NOW" = true ] && echo yes || echo no)
  elif [ -t 0 ]; then
    read -r -p "Install SNMP? MIB receivers, and an agent on UDP 161 sending the IS-12 tree and the tallies [y/N] " ans
    case "$ans" in [yY]*) SNMP_MODE=yes ;; *) SNMP_MODE=no ;; esac
  else
    SNMP_MODE=no
  fi
fi
SNMP_ON=$([ "$SNMP_MODE" = yes ] && echo true || echo false)
tap_json_set "$TAP_JSON" snmp "$SNMP_ON"
[ "$SNMP_ON" = true ] && echo "✔ SNMP installed (UDP 161; the Discovery bay's SNMP tab)" || echo "• SNMP not installed (install again with --snmp to add it)"

# The spectrolith, an install option (apps/spectrolith, Tap #36): "spectrolith" in tap.json and its worker
# ward-beck-spectrolith beside the Tap (it links the GPU library, so it is its own binary: prebuilt in a download,
# else built from apps/spectrolith/worker). Off unless asked; an upgrade keeps what tap.json says.
SPECTRO_NOW=$(sed -n 's/.*"spectrolith": *\(true\|false\).*/\1/p' "$TAP_JSON" 2>/dev/null | head -1 || true)
if [ "$SPECTRO_MODE" = auto ]; then
  SPECTRO_MODE=$([ "$SPECTRO_NOW" = true ] && echo yes || echo no)
fi
if [ "$SPECTRO_MODE" = yes ]; then
  if [ -f "$HERE/ward-beck-spectrolith-$ARCH" ]; then
    install -m 755 "$HERE/ward-beck-spectrolith-$ARCH" "$BIN_DIR/ward-beck-spectrolith"
  elif [ -f "$ROOT/apps/spectrolith/worker/Cargo.toml" ] && command -v cargo >/dev/null; then
    cargo build --release --manifest-path "$ROOT/apps/spectrolith/worker/Cargo.toml"
    install -m 755 "$ROOT/apps/spectrolith/worker/target/release/ward-beck-spectrolith" "$BIN_DIR/ward-beck-spectrolith"
  else
    echo "⚠ the spectrolith worker is not in this download and cannot be built here: spectrolith not installed"
    SPECTRO_MODE=no
  fi
fi
SPECTRO_ON=$([ "$SPECTRO_MODE" = yes ] && echo true || echo false)
tap_json_set "$TAP_JSON" spectrolith "$SPECTRO_ON"
if [ "$SPECTRO_ON" = true ]; then
  echo "✔ Spectrolith installed ($("$BIN_DIR/ward-beck-spectrolith" --probe 2>/dev/null || echo 'path unknown'); /api/spectrolith)"
else
  rm -f "$BIN_DIR/ward-beck-spectrolith"
  echo "• Spectrolith not installed (install again with --spectrolith to add it)"
fi

# The profile in tap.json (TEST MODE starts off on a new install; an upgrade keeps what it was)
tap_json_set "$TAP_JSON" profile "\"$PROFILE\""
tap_json_set "$TAP_JSON" test_mode false keep
echo "✔ Profile: $PROFILE (in $TAP_JSON; install again with --profile to change it and its firewall rules)"
if [ "$PROFILE" = lab ]; then tap_lab_check; fi

# Browsers: Chrome's Local Network Access blocks a public page (xtm.wbsps.ca, ward-beck.ca) from
# reaching the Tap on localhost until the user allows it. A browser policy allows the Ward-Beck
# sites up front (Chrome, Chromium, Brave, Edge read /etc/<browser>/policies/managed/*.json).
LNA_JSON='{ "LocalNetworkAccessAllowedForUrls": ["https://[*.]wbsps.ca", "https://[*.]ward-beck.ca", "https://[*.]ward-beck.com", "https://wardbecksystems.github.io", "https://[*.]apk.audio", "https://[*.]like.audio", "https://[*.]mccurdyradio.com", "https://[*.]mccurdyradio.ca", "https://[*.]mediaexchangelayer.com"] }'
lna_ok=""
for d in /etc/opt/chrome /etc/chromium /etc/chromium-browser /etc/brave /etc/opt/edge; do
  [ -d "$d" ] || [ "$d" = /etc/opt/chrome ] || continue
  if printf '%s\n' "$LNA_JSON" | { sudo -n sh -c "mkdir -p '$d/policies/managed' && cat > '$d/policies/managed/ward-beck-audio-tap.json'" 2>/dev/null \
       || { [ -t 0 ] && sudo sh -c "mkdir -p '$d/policies/managed' && cat > '$d/policies/managed/ward-beck-audio-tap.json'"; }; }; then
    lna_ok="$lna_ok ${d##*/}"
  fi
done
if [ -n "$lna_ok" ]; then
  echo "✔ Browsers allow the Ward-Beck sites to reach the Tap (policy:$lna_ok; restart the browser)"
else
  echo "• Browser policy not written (no sudo): Chrome asks once, choose Allow (or Site settings > Local network access)"
fi

# Firewall per profile (tap-profile.sh): the Tap's rules of every profile removed, then the profile's own opened.
# Only touches a firewall that is running.
tap_fw_apply "$PROFILE" "$SNMP_ON"

# The site (the XTM, "Tap with benefits"): copied beside as site.new, then swapped in, the one before kept as site.prev
remove_site() {
  rm -rf "$DATA_DIR/site" "$DATA_DIR/site.new" "$DATA_DIR/site.prev"
  rm -f "$DROPIN_DIR/site.conf"
  rmdir "$DROPIN_DIR" 2>/dev/null || true
}
if [ "$SITE_MODE" = no ]; then
  [ -d "$DATA_DIR/site" ] && echo "✔ The XTM removed (--no-site)"
  remove_site
elif [ -f "$HERE/site/index.html" ]; then
  mkdir -p "$DATA_DIR"
  rm -rf "$DATA_DIR/site.new"
  if command -v rsync >/dev/null; then rsync -a --delete "$HERE/site/" "$DATA_DIR/site.new/"; else cp -a "$HERE/site" "$DATA_DIR/site.new"; fi
  rm -rf "$DATA_DIR/site.prev"
  [ -d "$DATA_DIR/site" ] && mv "$DATA_DIR/site" "$DATA_DIR/site.prev"
  mv "$DATA_DIR/site.new" "$DATA_DIR/site"
  XV=$(sed -n 's/.*"xtm_version": *"\([^"]*\)".*/\1/p' "$DATA_DIR/site/site-version.json" 2>/dev/null || true)
  echo "✔ The XTM${XV:+ $XV} installed to: $DATA_DIR/site"
fi
SITE=""
[ -f "$DATA_DIR/site/index.html" ] && SITE="$DATA_DIR/site"

# The CBC test stack of the lab profile (lab/ in the package, Tap #11): the Tap's POWER and the lab supervision find
# it in the data folder. A clip fetched before stays.
if [ -f "$HERE/lab/docker-compose.mxl-demo.yml" ]; then
  mkdir -p "$DATA_DIR/lab"
  cp -a "$HERE/lab/." "$DATA_DIR/lab/"
  echo "✔ CBC test stack files installed to: $DATA_DIR/lab"
fi

# 2. Install systemd user service
mkdir -p "$SERVICE_DIR"
cp "$HERE/ward-beck-audio-tap.service" "$SERVICE_DIR/ward-beck-audio-tap.service"
if [ -n "$SITE" ]; then
  mkdir -p "$DROPIN_DIR"
  printf '[Service]\nEnvironment=WBS_SITE=%%h/.local/share/ward-beck-audio-tap/site\n' > "$DROPIN_DIR/site.conf"
  [ "$DATA_DIR" = "$HOME/.local/share/ward-beck-audio-tap" ] || printf '[Service]\nEnvironment=WBS_SITE=%s\n' "$SITE" > "$DROPIN_DIR/site.conf"
fi
systemctl --user daemon-reload
echo "✔ User service installed: $SERVICE_DIR/ward-beck-audio-tap.service${SITE:+ (with the XTM: $DROPIN_DIR/site.conf)}"

# 2b. The XTM audio bridge (pw-loopback: the desktop's sound as a capture source the XTM page can open without a
#     sharing banner). Installed at the lowest priority, passive, no reconnect: it can never become the default input
#     (a stalled bridge as the default hung every app recording from the default, REAPER included, 2026-12-11).
if command -v pw-loopback >/dev/null 2>&1; then
  cp "$HERE/xtm-audio-bridge.service" "$SERVICE_DIR/xtm-audio-bridge.service"
  systemctl --user daemon-reload
  systemctl --user enable xtm-audio-bridge.service >/dev/null 2>&1 || true
  systemctl --user restart xtm-audio-bridge.service || true
  echo "✔ XTM audio bridge installed (XTM_Audio_Source, never the default input)"
else
  echo "  (no pw-loopback: the XTM audio bridge is left out; PipeWire provides it)"
fi
# The default input back on a real one if the bridge, or one of the Tap's own monitors, holds it (after the bridge's
# restart has settled: the session manager falls back to its remembered choices for a moment).
if command -v pactl >/dev/null 2>&1; then
  sleep 2
  DEF_SRC=$(pactl get-default-source 2>/dev/null || true)
  case "$DEF_SRC" in
    XTM_Audio_Source|XTM_Audio_Bridge*|wbs_*)
      REAL_SRC=$(pactl list short sources 2>/dev/null | awk '{print $2}' | grep -v -E '\.monitor$|^XTM_|^wbs_' | head -1 || true)
      # no microphone or interface plugged in: a sound card's own monitor (hardware, never stalls), never the bridge
      [ -n "$REAL_SRC" ] || REAL_SRC=$(pactl list short sources 2>/dev/null | awk '{print $2}' | grep -E '^alsa_output\..*\.monitor$' | head -1 || true)
      if [ -n "$REAL_SRC" ]; then
        pactl set-default-source "$REAL_SRC" && echo "✔ Default input: $REAL_SRC (was $DEF_SRC)"
      else
        echo "  The default input is $DEF_SRC and no microphone or interface was found: pick one in the sound settings"
      fi
      ;;
  esac
fi

# 3. Enable and start service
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
echo "To view service logs: journalctl --user -u ward-beck-audio-tap.service -f"
echo "Log file:             ~/.local/state/ward-beck-audio-tap/tap.log  (diagnostics: http://127.0.0.1:8467/api/diagnostics)"
echo "===================================================================="
