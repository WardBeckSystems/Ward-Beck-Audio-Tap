#!/usr/bin/env bash
# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
# Installer for Ward-Beck Audio Tab daemon & systemd user service.
#
#   bash install.sh             the Tap; with the XTM too when this download has site/ beside it (the -site package)
#   bash install.sh --site      the Tap with the XTM ("Tap with benefits": http://localhost:8467/ is the XTM, offline)
#   bash install.sh --no-site   the Tap only (a site installed before is removed)
#   bash install.sh --snmp      with SNMP (MIB receivers, and an agent on UDP 161 sending the IS-12 tree and tallies)
#   bash install.sh --no-snmp   without it (a new install asks; an upgrade keeps the choice)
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
DROPIN_DIR="$SERVICE_DIR/ward-beck-audio-tab.service.d"

SITE_MODE=auto
SNMP_MODE=auto
for a in "$@"; do
  case "$a" in
    --site) SITE_MODE=yes ;;
    --no-site) SITE_MODE=no ;;
    --snmp) SNMP_MODE=yes ;;
    --no-snmp) SNMP_MODE=no ;;
    -h|--help) sed -n '3,15p' "$0"; exit 0 ;;
    *) echo "✘ unknown option: $a (--site, --no-site, --snmp, --no-snmp)"; exit 1 ;;
  esac
done
if [ "$SITE_MODE" = yes ] && [ ! -f "$HERE/site/index.html" ]; then
  echo "✘ --site: this download has no site/ (get ward-beck-audio-tap-linux-site.tar.gz)"; exit 1
fi

echo "===================================================================="
echo " Installing Ward-Beck Audio Tab"
echo "===================================================================="

# 1. The executable: the prebuilt one for this CPU from a release download, else built
#    from the source (Rust workspace: host/, plugin/, apps/, utils/; needs cargo: https://rustup.rs).
case "$(uname -m)" in
  x86_64|amd64) ARCH=x86_64 ;;
  aarch64|arm64) ARCH=arm64 ;;
  *) ARCH="$(uname -m)" ;;
esac
if [ -f "$HERE/ward-beck-audio-tab-$ARCH" ]; then
  BIN_SRC="$HERE/ward-beck-audio-tab-$ARCH"
  echo "• Using the prebuilt $ARCH binary from this download"
elif [ -f "$ROOT/host/Cargo.toml" ]; then
  command -v cargo >/dev/null || { echo "✘ cargo not found. Install Rust first: https://rustup.rs"; exit 1; }
  [ -f "$ROOT/Generators/rust/Cargo.toml" ] && [ -f "$ROOT/PTP/SRC/Cargo.toml" ] && [ -f "$ROOT/Watermark/Cargo.toml" ] && [ -f "$ROOT/modules/COMS.WBSps.ca/rust/Cargo.toml" ] || git -C "$ROOT" submodule update --init Generators PTP Watermark modules
  cargo build --release --manifest-path "$ROOT/Cargo.toml"
  BIN_SRC="$ROOT/target/release/ward-beck-audio-tab"
else
  echo "✘ No prebuilt binary for $ARCH in this download (have: $(ls "$HERE" | grep ward-beck-audio-tab- | tr '\n' ' '))"; exit 1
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
  if [ -n "$CHR" ] && { sudo -n $CHR >/dev/null 2>&1 || { [ -t 0 ] && sudo $CHR; }; }; then
    sudo -n systemctl enable --now chronyd 2>/dev/null || sudo -n systemctl enable --now chrony 2>/dev/null || true
    echo "✔ chrony installed (NTP tracking)"
  else
    echo "• chrony not installed: NTP tracking stays off${CHR:+ (sudo $CHR)}"
  fi
fi
mkdir -p "$BIN_DIR"
systemctl --user stop ward-beck-audio-tab.service 2>/dev/null || true
install -m 755 "$BIN_SRC" "$BIN_DIR/ward-beck-audio-tab"
echo "✔ Executable installed to: $BIN_DIR/ward-beck-audio-tab"
install -m 755 "$HERE/uninstall.sh" "$BIN_DIR/ward-beck-audio-tab-uninstall"
echo "✔ Uninstall later with:  ward-beck-audio-tab-uninstall"

# PTP sniffer (apk-ptp): UDP 319/320 and gPTP raw Ethernet need two capabilities.
# A new binary loses them, so grant them again on every install. Without a terminal
# to ask for the password, the Timing tab asks instead.
CAPS="cap_net_raw,cap_net_bind_service+ep"
if sudo -n setcap "$CAPS" "$BIN_DIR/ward-beck-audio-tab" 2>/dev/null \
   || { [ -t 0 ] && sudo setcap "$CAPS" "$BIN_DIR/ward-beck-audio-tab"; }; then
  echo "✔ PTP capabilities granted"
else
  echo "• PTP capabilities not granted (no sudo); the Timing tab will show the command"
fi

# Stream Deck (CONTROL rack, PUSH TO STREAM DECK): the Tap opens the deck through hidraw. A udev rule for
# vendor 0fd9 (Elgato) lets the service user open it: the logged-in seat (uaccess) and the user's own group.
UDEV_RULE=/etc/udev/rules.d/70-ward-beck-streamdeck.rules
UDEV_GROUP="$(id -gn)"
UDEV_TEXT="# Ward-Beck Audio Tap: Stream Deck (vendor 0fd9) for the Tap's service user. Removed by ward-beck-audio-tab-uninstall.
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
TAP_JSON="${XDG_CONFIG_HOME:-$HOME/.config}/ward-beck-audio-tap/tap.json"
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
mkdir -p "$(dirname "$TAP_JSON")"
if [ ! -s "$TAP_JSON" ]; then
  printf '{\n  "snmp": %s\n}\n' "$SNMP_ON" > "$TAP_JSON"
elif command -v python3 >/dev/null; then
  python3 - "$TAP_JSON" "$SNMP_ON" <<'PY'
import json, sys
p, on = sys.argv[1], sys.argv[2] == "true"
try:
    d = json.load(open(p))
except Exception:
    d = {}
d["snmp"] = on
open(p, "w").write(json.dumps(d, indent=2) + "\n")
PY
elif grep -q '"snmp"' "$TAP_JSON"; then
  sed -i "s/\"snmp\": *\(true\|false\)/\"snmp\": $SNMP_ON/" "$TAP_JSON"
else
  sed -i "0,/{/s//{\n  \"snmp\": $SNMP_ON,/" "$TAP_JSON"
fi
[ "$SNMP_ON" = true ] && echo "✔ SNMP installed (UDP 161; the Discovery bay's SNMP tab)" || echo "• SNMP not installed (install again with --snmp to add it)"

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

# Firewall: SAP 9875, PTP 319/320, mDNS 5353, RTP (AES67 / ST 2110-30 / ipMXL) and RTSP 9010/9011
# in from the network. Only touches a firewall that is running.
fw() { sudo -n "$@" >/dev/null 2>&1 || { [ -t 0 ] && sudo "$@" >/dev/null; }; }
if command -v ufw >/dev/null && grep -qs "^ENABLED=yes" /etc/ufw/ufw.conf; then
  { [ "$SNMP_ON" != true ] || fw ufw allow proto udp to any port 161 comment 'Ward-Beck Audio Tap SNMP'; } \
    && fw ufw allow proto udp to any port 319,320,5353,9875 comment 'Ward-Beck Audio Tap' \
    && fw ufw allow proto udp to 224.0.0.0/4 port 5004:65535 comment 'Ward-Beck Audio Tap RTP' \
    && fw ufw allow proto tcp to any port 9010,9011 comment 'Ward-Beck Audio Tap RTSP' \
    && echo "✔ Firewall (ufw) open for the Tap" || echo "• Firewall (ufw) not changed (no sudo)"
elif command -v firewall-cmd >/dev/null && firewall-cmd --state >/dev/null 2>&1; then
  ok=1
  SNMP_PORT=""; [ "$SNMP_ON" = true ] && SNMP_PORT=161/udp
  for p in 319/udp 320/udp 5353/udp 9875/udp 9010/tcp 9011/tcp $SNMP_PORT; do
    fw firewall-cmd --permanent --add-port="$p" || ok=""
  done
  fw firewall-cmd --permanent --add-rich-rule='rule family=ipv4 destination address=224.0.0.0/4 port port=5004-65535 protocol=udp accept' || ok=""
  [ -n "$ok" ] && fw firewall-cmd --reload && echo "✔ Firewall (firewalld) open for the Tap" || echo "• Firewall (firewalld) not changed (no sudo)"
else
  echo "✔ No firewall running: nothing to open"
fi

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

# 2. Install systemd user service
mkdir -p "$SERVICE_DIR"
cp "$HERE/ward-beck-audio-tab.service" "$SERVICE_DIR/ward-beck-audio-tab.service"
if [ -n "$SITE" ]; then
  mkdir -p "$DROPIN_DIR"
  printf '[Service]\nEnvironment=WBS_SITE=%%h/.local/share/ward-beck-audio-tap/site\n' > "$DROPIN_DIR/site.conf"
  [ "$DATA_DIR" = "$HOME/.local/share/ward-beck-audio-tap" ] || printf '[Service]\nEnvironment=WBS_SITE=%s\n' "$SITE" > "$DROPIN_DIR/site.conf"
fi
systemctl --user daemon-reload
echo "✔ User service installed: $SERVICE_DIR/ward-beck-audio-tab.service${SITE:+ (with the XTM: $DROPIN_DIR/site.conf)}"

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
systemctl --user enable ward-beck-audio-tab.service
systemctl --user restart ward-beck-audio-tab.service
echo "✔ Service enabled and started via systemctl --user"

echo ""
if [ -n "$SITE" ]; then
  echo "Installed: the Tap with the XTM. Open http://localhost:8467/ (works offline; the Tap's page: http://localhost:8467/tap)"
  [ -t 1 ] && { xdg-open "http://localhost:8467/" >/dev/null 2>&1 & } || true
else
  echo "Installed: the Tap only. Open https://ward-beck.ca or https://xtm.wbsps.ca"
fi
echo "Ward-Beck Audio Tab is now active at: http://127.0.0.1:8467"
echo "To view service logs: journalctl --user -u ward-beck-audio-tab.service -f"
echo "Log file:             ~/.local/state/ward-beck-audio-tap/tap.log  (diagnostics: http://127.0.0.1:8467/api/diagnostics)"
echo "===================================================================="
