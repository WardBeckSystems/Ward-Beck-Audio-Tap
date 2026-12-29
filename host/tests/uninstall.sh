#!/usr/bin/env bash
# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
# The uninstallers leave nothing of the Tap behind without a word (Tap #51), and the installer's real-time line works
# (Tap #59). Nothing of this computer is touched: the Linux part runs in a clean Ubuntu container, the macOS part with
# its own HOME and stand-ins for the system's programs.
#
# Linux, with the real sudo, the uncomplicated firewall (`ufw`) and PAM, and a user with a password at a real terminal
# (a pty):
#   - the install of the full profile writes the policy, the Stream Deck rule, the firewall rules and the group
#     membership,
#     and the next login has the real-time priority;
#   - the uninstall with no terminal, and with the password refused, names each part and its command, and goes on;
#   - the printed commands, pasted in a root shell, remove the parts;
#   - the uninstall at a terminal, with the password typed once, leaves no rule, policy or udev file.
#
#   bash host/tests/uninstall.sh            needs docker and the network (ubuntu:24.04, its sudo, its firewall and python3)
#   bash host/tests/uninstall.sh macos      only the part with stand-ins (no docker)
set -uo pipefail
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
fail=0
OUT=/dev/null
pass() { echo "  ok  $1"; }
bad() { echo "  FAIL $1"; fail=1; sed 's/^/       | /' "$OUT" | tail -60; }
eq() { if [ "$2" = "$3" ]; then pass "$1"; else bad "$1: got [$2] want [$3]"; fi; }
says() { if grep -qF -- "$2" "$OUT"; then pass "$1"; else bad "$1: no line [$2]"; fi; }
says_not() { if grep -qF -- "$2" "$OUT"; then bad "$1: it says [$2]"; else pass "$1"; fi; }

# --- in the container -------------------------------------------------------------------------------------------------
in_container() {
  OUT=/tmp/out
  export DEBIAN_FRONTEND=noninteractive
  { apt-get update && apt-get install -y sudo ufw python3 udev; } >/tmp/apt.log 2>&1 || { tail -5 /tmp/apt.log; exit 1; }
  useradd -m -s /bin/bash -G sudo tester; echo tester:secret | chpasswd
  # what PipeWire's package brings
  groupadd -r pipewire; printf '@pipewire   - rtprio  95\n' > /etc/security/limits.d/25-pw-rlimits.conf
  # a download, with a Tap that does nothing, and no user services here
  cp -rL /w/linux /tmp/dl
  cp /w/SUB\ MODULE\ -\ SUB\ MODULE\ -\ core/linux/*.tsv /tmp/dl/
  printf '#!/bin/sh\nexit 0\n' > "/tmp/dl/ward-beck-audio-tap-$(uname -m | sed 's/aarch64/arm64/')"; chmod 755 /tmp/dl/ward-beck-audio-tap-*
  for tool in systemctl setcap; do printf '#!/bin/sh\nexit 0\n' > /usr/local/bin/$tool; chmod 755 /usr/local/bin/$tool; done
  # at_terminal <password> <command>: runs it as tester at a terminal, answers each password prompt; prints the number
  # of prompts
  cat > /tmp/at_terminal.py <<'PY'
import os, pty, pwd, sys
password, command = sys.argv[1], sys.argv[2]
process_id, terminal = pty.fork()
if process_id == 0:
    # not "su -c": it starts a new session, which has no terminal
    user = pwd.getpwnam("tester")
    os.initgroups(user.pw_name, user.pw_gid); os.setgid(user.pw_gid); os.setuid(user.pw_uid); os.chdir(user.pw_dir)
    os.execve("/bin/bash", ["bash", "-c", command], {"HOME": user.pw_dir, "USER": user.pw_name, "PATH": os.environ["PATH"], "TERM": "dumb"})
pending, prompts, out = b"", 0, open("/tmp/out", "wb")
while True:
    try:
        chunk = os.read(terminal, 4096)
    except OSError:
        break
    if not chunk:
        break
    out.write(chunk); out.flush(); pending += chunk
    if pending.rstrip().endswith(b"password for tester:"):
        prompts += 1; pending = b""; os.write(terminal, password.encode() + b"\n")
exit_code = os.waitstatus_to_exitcode(os.waitpid(process_id, 0)[1])
print(exit_code, prompts)
PY
  at_terminal() { su tester -c 'sudo -k'; python3 -I /tmp/at_terminal.py "$1" "$2"; }
  POLICY=/etc/opt/chrome/policies/managed/ward-beck-audio-tap.json
  UDEV=/etc/udev/rules.d/70-ward-beck-streamdeck.rules
  # What the port table (linux/tap-ports.tsv) says (Tap #91), read by the installer's own function: the rules of the full
  # profile with SNMP (Simple Network Management Protocol; every line of the list starts ticked, Tap #78), and the ports
  # of every profile that the uninstaller closes. A row added to the table changes these counts by itself.
  # shellcheck source=linux/tap-profile.sh
  . /w/linux/tap-profile.sh
  RULES=$(tap_firewall_rules full true | wc -l)
  REMOVED_PORTS=$(tap_firewall_all | grep -vc '^rtp ')
  here() { echo "$([ -e $POLICY ] && echo policy) $([ -e $UDEV ] && echo udev) $(ufw show added | grep -c 'Ward-Beck Audio Tap')"; }
  UNINSTALLER=/home/tester/.local/bin/ward-beck-audio-tap-uninstall
  install_it() { at_terminal secret 'TAP_FW=ufw bash /tmp/dl/install.sh --profile full --yes --without gstreamer' >/dev/null; }

  echo "Linux: the install"
  ufw allow 2222/tcp comment 'somebody else' >/dev/null
  eq "no real-time priority before" "$(su - tester -c 'ulimit -r')" 0
  install_it
  eq "the policy, the rule, the firewall rules" "$(here)" "policy udev $RULES"
  says "it says to log in again" "Log out and log in again (or restart the computer)"
  eq "the next login has the priority" "$(su - tester -c 'id -nG | grep -cw pipewire; ulimit -r' | paste -sd/)" 1/95
  eq "  and gets SCHED_FIFO 30" "$(su - tester -c 'chrt -f 30 echo yes' 2>&1)" yes

  echo "Linux: the uninstall with no terminal and no password"
  su tester -c 'sudo -k'; su - tester -c "bash $UNINSTALLER" </dev/null >$OUT 2>&1
  eq "it ends well, the program is gone" "$?/$([ -e /home/tester/.local/bin/ward-beck-audio-tap ] && echo here)" 0/
  eq "the system parts are still here" "$(here)" "policy udev $RULES"
  says "it names the policy" "sudo rm $POLICY"
  says "it names the Stream Deck rule" "sudo rm $UDEV"
  says "it names the firewall rules" 'any ufw rules marked "Ward-Beck Audio Tap"'
  says "it names the group" "sudo gpasswd -d tester pipewire"
  # the printed commands, as a person pastes them
  sed -n 's/^      sudo /sudo /p' $OUT > /tmp/paste.sh
  bash /tmp/paste.sh >/tmp/paste.log 2>&1
  eq "the printed commands remove them" "$(here)" "  0"
  eq "  and no other rule" "$(ufw show added | grep -c 2222)" 1

  echo "Linux: the uninstall with the password refused"
  install_it; eq "installed again" "$(here)" "policy udev $RULES"
  eq "it asks (three tries), and ends well" "$(at_terminal wrong "bash $UNINSTALLER")" "0 3"
  eq "the system parts are still here" "$(here)" "policy udev $RULES"
  says "it names the policy" "sudo rm $POLICY"; says "it names the firewall rules" 'any ufw rules marked'

  echo "Linux: the uninstall at a terminal"
  install_it
  eq "it asks one time" "$(at_terminal secret "bash $UNINSTALLER")" "0 1"
  eq "no policy, no udev rule, no firewall rule" "$(here)" "  0"
  eq "  and no other rule removed" "$(ufw show added | grep -c 2222)" 1
  says_not "it names nothing" "still here"

  echo "Linux: firewalld (a stand-in that writes what it is told)"
  printf '#!/bin/sh\necho "$*" >> /tmp/fwd.log\n' > /usr/local/bin/firewall-cmd; chmod 755 /usr/local/bin/firewall-cmd
  : > /tmp/fwd.log; chmod 666 /tmp/fwd.log
  install_it; : > /tmp/fwd.log
  su tester -c 'sudo -k'; su - tester -c "bash $UNINSTALLER" </dev/null >$OUT 2>&1
  says "with no password it names the ports" "the Tap's firewalld ports, those of them that are open: 319/udp"
  eq "  and changes nothing" "$(grep -c permanent /tmp/fwd.log)" 0
  install_it; : > /tmp/fwd.log; at_terminal secret "bash $UNINSTALLER" >/dev/null
  eq "at a terminal: every port, the multicast rule, the reload" "$(grep -c -- --remove-port= /tmp/fwd.log)/$(grep -c 'remove-rich-rule=rule family=ipv4 destination address=224.0.0.0/4 ' /tmp/fwd.log)/$(grep -c -- --reload /tmp/fwd.log)" "$REMOVED_PORTS/1/1"
  says_not "  it names nothing" "still here"
  exit "$fail"
}
[ "${1:-}" != --in-container ] || in_container

# --- macOS, with stand-ins --------------------------------------------------------------------------------------------
macos() {
  local TEMPORARY_FOLDER TEST_HOME APPLICATION_FOLDER BASH_PROGRAM
  TEMPORARY_FOLDER=$(mktemp -d); TEST_HOME=$TEMPORARY_FOLDER/home; OUT=$TEMPORARY_FOLDER/out; BASH_PROGRAM=${BASH_UNDER_TEST:-$(command -v bash)}
  APPLICATION_FOLDER="$TEST_HOME/Library/Application Support/Ward-Beck/Audio Tap"
  mkdir -p "$TEMPORARY_FOLDER/bin"
  local tool
  for tool in id rm rmdir dirname; do ln -s "$(command -v $tool)" "$TEMPORARY_FOLDER/bin/$tool"; done
  printf '#!/bin/sh\nexit 0\n' > "$TEMPORARY_FOLDER/bin/launchctl"
  # defaults: a file for each policy that is here. sudo: refuses, until the file admin is there.
  # shellcheck disable=SC2016
  printf '#!/bin/sh\npolicy_file="%s/pol/${2##*/}"\ncase "$1" in read) [ -e "$policy_file" ] ;; delete) %s "$policy_file" ;; esac\n' "$TEMPORARY_FOLDER" "$(command -v rm)" > "$TEMPORARY_FOLDER/bin/defaults"
  # shellcheck disable=SC2016
  printf '#!/bin/sh\necho "$*" >> "%s/sudo.log"\n[ -e "%s/admin" ] || exit 1\ncase "$1" in -n|-v) exit 0 ;; *socketfilterfw) exit 0 ;; esac\nexec "$@"\n' "$TEMPORARY_FOLDER" "$TEMPORARY_FOLDER" > "$TEMPORARY_FOLDER/bin/sudo"
  chmod +x "$TEMPORARY_FOLDER/bin/launchctl" "$TEMPORARY_FOLDER/bin/defaults" "$TEMPORARY_FOLDER/bin/sudo"
  fresh() { rm -rf "$TEST_HOME" "$TEMPORARY_FOLDER/pol"; mkdir -p "$APPLICATION_FOLDER" "$TEMPORARY_FOLDER/pol"; echo x > "$APPLICATION_FOLDER/ward-beck-audio-tap"; echo x > "$TEMPORARY_FOLDER/pol/com.google.Chrome"; : > "$TEMPORARY_FOLDER/sudo.log"; }
  go() { env -i HOME="$TEST_HOME" PATH="$TEMPORARY_FOLDER/bin" "$BASH_PROGRAM" "$ROOT/macos/uninstall.sh" </dev/null >"$OUT" 2>&1; }
  echo "macOS: no password"
  fresh; go
  eq "the program is gone, the policy is here" "$([ -e "$APPLICATION_FOLDER" ] && echo app)/$(ls "$TEMPORARY_FOLDER/pol")" /com.google.Chrome
  says "it names the firewall entry" "socketfilterfw --remove \"$APPLICATION_FOLDER/ward-beck-audio-tap\""
  says "it names the policy" 'sudo defaults delete "/Library/Managed Preferences/com.google.Chrome" LocalNetworkAccessAllowedForUrls'
  says_not "only the policy that is here" com.microsoft.Edge
  echo "macOS: the administrator"
  fresh; touch "$TEMPORARY_FOLDER/admin"; go
  eq "the program and the policy are gone" "$([ -e "$APPLICATION_FOLDER" ] && echo app)/$(ls "$TEMPORARY_FOLDER/pol")" /
  if grep -q "socketfilterfw --remove" "$TEMPORARY_FOLDER/sudo.log"; then pass "the firewall entry"; else bad "the firewall entry"; fi
  says_not "it names nothing" "still here"
  rm -rf "$TEMPORARY_FOLDER"
}
macos
if [ "${1:-}" != macos ]; then
  # SYS_RESOURCE: PAM may raise the limits at the login, as on a computer
  docker run --rm --cap-add SYS_RESOURCE --cap-add NET_ADMIN -v "$ROOT:/w:ro" ubuntu:24.04 bash /w/host/tests/uninstall.sh --in-container || fail=1
fi
echo
if [ "$fail" = 0 ]; then echo "uninstall: all passed"; else echo "uninstall: FAILED"; fi
exit "$fail"
