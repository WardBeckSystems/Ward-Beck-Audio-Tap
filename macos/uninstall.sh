#!/usr/bin/env bash
# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
# Removes the Ward-Beck Audio Tap for this user (logs are kept), and its firewall entry (the same for every profile).
#   bash uninstall.sh           tap.json (the profile, TEST MODE, the SNMP (Simple Network Management Protocol) choice)
#                               stays for a reinstall
#   bash uninstall.sh --purge   tap.json too
# It asks for your password one time, for the firewall entry and the browser policy; without it, it names what stays
# and how to remove it.
PURGE=0
[ "${1:-}" = --purge ] && PURGE=1
LABEL="ca.ward-beck.audio-tap"
launchctl bootout "gui/$(id -u)/$LABEL" 2>/dev/null || true
rm -f "$HOME/Library/LaunchAgents/$LABEL.plist"
DESTINATION="$HOME/Library/Application Support/Ward-Beck/Audio Tap"
FIREWALL_TOOL=/usr/libexec/ApplicationFirewall/socketfilterfw
KEY=LocalNetworkAccessAllowedForUrls
# Why: the firewall list names the programs; when it cannot be read, a program that is here may have an entry.
firewall_has() {
  local listed_applications
  listed_applications=$("$FIREWALL_TOOL" --listapps 2>/dev/null)
  if [ -n "$listed_applications" ]; then case "$listed_applications" in *"Audio Tap/$1"*) return 0 ;; *) return 1 ;; esac; fi
  [ "${2:-}" != removed ] && [ -e "$DESTINATION/$1" ]
}
policy_has() { defaults read "/Library/Managed Preferences/$1" "$KEY" >/dev/null 2>&1; }
# The firewall entry and the browser policy need the administrator (Tap #51). The password is asked one time; with no
# terminal, or no password, the rest is removed all the same, and the end names what stays and the command for it.
FIREWALL_HERE=(); POLICIES_HERE=(); LEFT=""
for program_name in ward-beck-audio-tap ward-beck-audio-tab; do
  firewall_has "$program_name" || continue
  "$FIREWALL_TOOL" --remove "$DESTINATION/$program_name" >/dev/null 2>&1   # some Macs let an administrator do this with no password
  ! firewall_has "$program_name" || FIREWALL_HERE+=("$program_name")
done
for browser_domain in com.google.Chrome com.microsoft.Edge com.brave.Browser; do ! policy_has "$browser_domain" || POLICIES_HERE+=("$browser_domain"); done
ROOT=no
if [ $((${#FIREWALL_HERE[@]} + ${#POLICIES_HERE[@]})) -gt 0 ]; then
  if sudo -n true 2>/dev/null; then ROOT=yes
  elif [ -t 0 ]; then
    echo "Your password removes the system parts too: firewall entry, browser policy (Ctrl+D leaves them)."
    if sudo -v; then ROOT=yes; fi
  fi
fi
as_root() { [ "$ROOT" = yes ] && sudo "$@" >/dev/null 2>&1; }
stays() { LEFT="$LEFT  • $1"$'\n'"      $2"$'\n'; }
for program_name in ${FIREWALL_HERE[@]+"${FIREWALL_HERE[@]}"}; do
  if ! as_root "$FIREWALL_TOOL" --remove "$DESTINATION/$program_name" || firewall_has "$program_name" removed; then
    stays "the firewall entry of $program_name" "sudo $FIREWALL_TOOL --remove \"$DESTINATION/$program_name\""
  fi
done
for browser_domain in ${POLICIES_HERE[@]+"${POLICIES_HERE[@]}"}; do
  as_root defaults delete "/Library/Managed Preferences/$browser_domain" "$KEY" \
    || stays "the browser policy of $browser_domain" "sudo defaults delete \"/Library/Managed Preferences/$browser_domain\" $KEY"
done
# the whole folder: the binary and, for a with-the-XTM (Ward-Beck XTM console) install, its site/ (and site.prev)
rm -rf "$DESTINATION"
echo "Ward-Beck Audio Tap removed. Logs kept in ~/Library/Logs/Ward-Beck Audio Tap"
TAP_JSON="$HOME/Library/Application Support/Ward-Beck Audio Tap/tap.json"
if [ "$PURGE" = 1 ]; then
  rm -f "$TAP_JSON"; rmdir "$(dirname "$TAP_JSON")" 2>/dev/null || true
  echo "tap.json removed (--purge)"
elif [ -f "$TAP_JSON" ]; then
  echo "Kept $TAP_JSON (the profile for a reinstall; --purge removes it)"
fi
if [ -n "$LEFT" ]; then
  echo "These parts need the administrator and are still here. Each command removes its part:"
  printf '%s' "$LEFT"
fi
