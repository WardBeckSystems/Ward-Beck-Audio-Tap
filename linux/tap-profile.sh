#!/usr/bin/env bash
# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
# The install profile for the Linux installer (sourced by install.sh and host/tests/install-profile.sh):
# which profile, the keys in tap.json, and the firewall rules each profile opens (docs/INSTALL-PROFILES.md §2).
#
#   profile   firewall, in from the network: the rows of tap-ports.tsv (the one table of the firewall and the binds,
#             Tap #83: a control port of the Tap binds 0.0.0.0 only in a profile that opens it, else 127.0.0.1)
#   local     nothing
#   listen    UDP 319/320 (PTP), 5353 (mDNS), 9875 (SAP), RTP multicast 224.0.0.0/4 ports 5004-65535; no TCP
#   full      listen + TCP 9010/9011 (RTSP), 9000 (Ember+), 9012-9016 (NMOS node, IS-07, IS-12, ST 2138, RPC),
#             UDP+TCP 9017 (OSC), and UDP 161 when SNMP is installed
#   lab       full + TCP 8010/8011 (NMOS registry), 5000 (AMWA testing), 9600-9602 and 9699 (CBC MXL stack),
#             3000 (NVIDIA NMOS controller page)
#
# Every rule carries the comment "Ward-Beck Audio Tap…" (ufw), and tap_fw_apply first removes every rule of every
# profile, so a profile change (listen -> full -> listen) leaves no stale rule.
# Test hooks: WBS_INSTALL_TTY=1 asks as if stdin were a terminal; TAP_FW=ufw|firewalld|none picks the firewall;
# TAP_FW_DRY=1 prints the firewall commands instead of running them.

# Why: the installer accepts only the names the Tap knows (utils/common/src/profile.rs Profile::parse).
tap_profile_valid() {
  case "${1:-}" in listen|local|full|lab) return 0 ;; *) return 1 ;; esac
}

# Why: an upgrade keeps the profile chosen before; this reads it from tap.json (prints nothing when there is none).
tap_profile_read() {
  [ -s "$1" ] || return 0
  sed -n 's/.*"profile": *"\([a-z]*\)".*/\1/p' "$1" 2>/dev/null | head -1 || true
}

# Why: a new install has no default profile (the user picks every time); with a terminal a numbered menu asks, without
# one the choice must come on the command line.
# tap_profile_choose <--profile value or ""> <profile in tap.json or ""> <offer lab: yes|no>
# Prints the profile. Exit status 2, with the reason on stderr, when it cannot choose.
tap_profile_choose() {
  local flag="$1" now="$2" lab="$3" ans n
  if [ -n "$flag" ]; then
    tap_profile_valid "$flag" || { echo "✘ --profile $flag: not a profile (listen, local, full, lab)" >&2; return 2; }
    if [ "$flag" = lab ] && [ "$lab" != yes ]; then
      echo "✘ --profile lab: Linux only (the lab runs the NMOS toolkit and the CBC stack in Docker)" >&2; return 2
    fi
    echo "$flag"; return 0
  fi
  if tap_profile_valid "$now"; then echo "$now"; return 0; fi
  if [ ! -t 0 ] && [ "${WBS_INSTALL_TTY:-}" != 1 ]; then
    echo "✘ New install and no terminal to ask: give --profile listen|local|full$([ "$lab" = yes ] && echo '|lab')" >&2
    return 2
  fi
  {
    echo "Install profile (what this Tap may do on the network):"
    echo "  1  Listen only   receive and meter streams; sends and announces nothing"
    echo "  2  Full node     receive, transmit and announce (SAP, RAVENNA, NMOS, RTSP)"
    echo "  3  Local only    this computer only: no network at all"
    [ "$lab" = yes ] && echo "  4  Lab           Full node + the NMOS toolkit and the CBC stack in Docker"
  } >&2
  n=3; [ "$lab" = yes ] && n=4
  while :; do
    printf 'Profile [1-%s]: ' "$n" >&2
    read -r ans || { echo >&2; echo "✘ No profile chosen" >&2; return 2; }
    case "$ans" in
      1|listen) echo listen; return 0 ;;
      2|full) echo full; return 0 ;;
      3|local) echo local; return 0 ;;
      4|lab) [ "$lab" = yes ] && { echo lab; return 0; } ;;
    esac
    echo "  Type a number from 1 to $n (there is no default)." >&2
  done
}

# Why: one place merges a key into tap.json, so the profile, SNMP and TEST MODE keys never overwrite each other.
# tap_json_set <file> <key> <JSON value> [keep]: with "keep", a key already there is left as it is.
tap_json_set() {
  local f="$1" k="$2" v="$3" keep="${4:-}"
  mkdir -p "$(dirname "$f")"
  if [ ! -s "$f" ]; then
    printf '{\n  "%s": %s\n}\n' "$k" "$v" > "$f"
  elif command -v python3 >/dev/null; then
    python3 -I - "$f" "$k" "$v" "$keep" <<'PY'
import json, sys
p, k, v, keep = sys.argv[1], sys.argv[2], json.loads(sys.argv[3]), sys.argv[4] == "keep"
try:
    d = json.load(open(p))
except Exception:
    d = {}
if not (keep and k in d):
    d[k] = v
open(p, "w").write(json.dumps(d, indent=2) + "\n")
PY
  elif grep -q "\"$k\"" "$f"; then
    [ "$keep" = keep ] || sed -i -E "s/\"$k\": *(\"[^\"]*\"|true|false|null|[0-9]+)/\"$k\": $v/" "$f"
  else
    sed -i "0,/{/s//{\n  \"$k\": $v,/" "$f"
  fi
}

# Why: one table drives the rules a profile opens, the ones every change removes, and the Tap's binds (tap-ports.tsv,
# beside this file; TAP_PORTS names another). tap_fw_rules <profile> <snmp true|false>: one rule a line,
# "<udp|tcp|rtp> <port or first-last>", in the order of the table.
TAP_PORTS=${TAP_PORTS:-$(dirname "${BASH_SOURCE[0]}")/tap-ports.tsv}
tap_fw_rules() {
  local profile="$1" snmp="$2" tier proto port
  [ -r "$TAP_PORTS" ] || { echo "✘ $TAP_PORTS: missing (the table of the firewall)" >&2; return 1; }
  while read -r tier proto port _; do
    case "$tier" in ''|'#'*) continue ;; esac
    case "$profile:$tier" in
      listen:listen|full:listen|full:full|lab:listen|lab:full|lab:lab) ;;
      full:snmp|lab:snmp) [ "$snmp" = true ] || continue ;;
      *) continue ;;
    esac
    echo "$proto $port"
  done < "$TAP_PORTS"
}

# Why: the rules of every profile together: what a profile change, and the uninstaller, take away.
tap_fw_all() {
  tap_fw_rules lab true
}

# Why: the firewall needs root; sudo without a password, else with one when a person is at the terminal.
# In TAP_FW_DRY mode it prints the command instead.
tap_fw_run() {
  if [ "${TAP_FW_DRY:-}" = 1 ]; then echo "$*"; return 0; fi
  sudo -n "$@" >/dev/null 2>&1 || { [ -t 0 ] && sudo "$@" >/dev/null; }
}

# Why: only a firewall that is running is touched; prints ufw, firewalld or none.
tap_fw_kind() {
  if [ -n "${TAP_FW:-}" ]; then echo "$TAP_FW"
  elif command -v ufw >/dev/null && grep -qs "^ENABLED=yes" /etc/ufw/ufw.conf; then echo ufw
  elif command -v firewall-cmd >/dev/null && firewall-cmd --state >/dev/null 2>&1; then echo firewalld
  else echo none; fi
}

# Why: a profile change must shrink the rules too; this removes the Tap's rules of every profile.
tap_fw_close() {
  local kind="$1" proto port
  case "$kind" in
    ufw)
      if [ "${TAP_FW_DRY:-}" = 1 ]; then echo "ufw delete (every rule commented Ward-Beck Audio Tap)"; return 0; fi
      { sudo -n ufw status numbered 2>/dev/null || { [ -t 0 ] && sudo ufw status numbered; }; } \
        | grep "Ward-Beck Audio Tap" | grep -o '^\[ *[0-9]*' | tr -d '[ ' | sort -rn \
        | while read -r n; do tap_fw_run ufw --force delete "$n"; done || true  # no sudo and no terminal: nothing to read
      ;;
    firewalld)
      while read -r proto port; do
        if [ "$proto" = rtp ]; then
          tap_fw_run firewall-cmd --permanent --remove-rich-rule="rule family=ipv4 destination address=224.0.0.0/4 port port=$port protocol=udp accept" || true
        else
          tap_fw_run firewall-cmd --permanent --remove-port="$port/$proto" || true
        fi
      done < <(tap_fw_all)
      ;;
  esac
  return 0
}

# Why: opens what the profile needs, after removing what any profile opened before.
# tap_fw_apply <profile> <snmp true|false>; prints one line saying what it did.
tap_fw_apply() {
  local profile="$1" snmp="$2" kind proto port ok=1
  kind=$(tap_fw_kind)
  if [ "$kind" = none ]; then echo "✔ No firewall running: nothing to open"; return 0; fi
  tap_fw_close "$kind"
  while read -r proto port; do
    [ -n "$proto" ] || continue
    case "$kind:$proto" in
      ufw:rtp) tap_fw_run ufw allow proto udp to 224.0.0.0/4 port "${port/-/:}" comment 'Ward-Beck Audio Tap RTP' || ok="" ;;
      ufw:*) tap_fw_run ufw allow proto "$proto" to any port "${port/-/:}" comment "Ward-Beck Audio Tap $profile" || ok="" ;;
      firewalld:rtp) tap_fw_run firewall-cmd --permanent --add-rich-rule="rule family=ipv4 destination address=224.0.0.0/4 port port=$port protocol=udp accept" || ok="" ;;
      firewalld:*) tap_fw_run firewall-cmd --permanent --add-port="$port/$proto" || ok="" ;;
    esac
  done < <(tap_fw_rules "$profile" "$snmp")
  [ "$kind" = firewalld ] && { tap_fw_run firewall-cmd --reload || ok=""; }
  if [ -z "$ok" ]; then echo "• Firewall ($kind) not changed (no sudo)"
  elif [ "$profile" = local ]; then echo "✔ Firewall ($kind): nothing open for the Tap (local only)"
  else echo "✔ Firewall ($kind) open for the Tap ($profile)"; fi
}

# Why: the lab profile runs the NMOS toolkit and the CBC stack in Docker as this user; say now what is missing
# rather than leave the lab racks dark. tap_lab_check [ask]: "ask" also asks for the NVIDIA key (tap_nv_pull).
tap_lab_check() {
  if ! command -v docker >/dev/null; then
    echo "• Lab: Docker not found. Install Docker Engine (docs.docker.com/engine/install), then: sudo usermod -aG docker $USER, and log out and in"
  elif ! docker info >/dev/null 2>&1; then
    if id -nG | tr ' ' '\n' | grep -qx docker; then
      echo "• Lab: Docker does not answer (sudo systemctl enable --now docker), or log out and in for the docker group"
    else
      echo "• Lab: $USER is not in the docker group: sudo usermod -aG docker $USER, then log out and in"
    fi
  else
    echo "✔ Lab: Docker ready (for the NMOS toolkit and the CBC stack)"
    tap_nv_pull "${1:-}"
  fi
}

# Why: the installer lists the NVIDIA image only when Docker works here and the image is not in it yet.
TAP_NV_IMAGE="nvcr.io/nvidia/holoscan-for-media/controller-ui:0.8.0"
tap_nv_missing() {
  command -v docker >/dev/null && docker info >/dev/null 2>&1 && ! docker image inspect "$TAP_NV_IMAGE" >/dev/null 2>&1
}

# Why: NVIDIA's NMOS controller (Tap #12) is on NGC under the NVIDIA AI Product Agreement, behind a sign-in. The person
# at the terminal signs in with their NGC API key (that accepts the terms) and pulls it; the key goes to docker login
# only, the installer keeps nothing. Not asked for (left out, --yes), no terminal, or an empty key: skipped, and the TOOLKIT key tells how later.
# Keep the image in step with NV_IMAGE in modules/NMOS-IS-04.WBSps.ca/rust/src/nvidia.rs.
tap_nv_pull() {
  local img="$TAP_NV_IMAGE" key
  if docker image inspect "$img" >/dev/null 2>&1; then echo "✔ Lab: NVIDIA NMOS controller image here"; return 0; fi
  if [ "${1:-}" != ask ] || { [ ! -t 0 ] && [ "${WBS_INSTALL_TTY:-}" != 1 ]; }; then
    echo "• Lab: NVIDIA NMOS controller not pulled (left out, or nobody to ask for the key): docker login nvcr.io -u '\$oauthtoken' && docker pull $img"; return 0
  fi
  echo "  The NVIDIA NMOS controller is on NVIDIA NGC under the NVIDIA AI Product Agreement." >&2
  echo "  An NGC API key signs you in and accepts those terms (Enter alone: skip)." >&2
  read -r -s -p "  NGC API key: " key || key=""; echo >&2
  if [ -z "$key" ]; then echo "• Lab: NVIDIA NMOS controller skipped"; return 0; fi
  if printf '%s' "$key" | docker login nvcr.io -u '$oauthtoken' --password-stdin >/dev/null 2>&1 && docker pull -q "$img" >/dev/null; then
    echo "✔ Lab: NVIDIA NMOS controller pulled (the Tap runs it on :3000)"
  else
    echo "• Lab: NVIDIA NMOS controller not pulled (sign-in or pull failed); the TOOLKIT key gives the commands"
  fi
  key=""
}
