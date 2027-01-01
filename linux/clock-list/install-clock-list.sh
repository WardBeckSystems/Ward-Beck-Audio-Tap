#!/bin/sh
# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
# Installs the root job of the clock list (XTM (Ward-Beck XTM console) issue WardBeckSystems/XTM.WBSps.ca#447, Part 2). Off unless a person
# runs this: the Audio Tap installer does not run it.
#
# Usage: sudo linux/clock-list/install-clock-list.sh DATA_FOLDER
#   DATA_FOLDER: where the Audio Tap keeps its log (clock-list.words is written beside it), for example
#   /home/operator/.local/share/ward-beck-audio-tap
#
# It needs chrony as the time service. It writes /usr/local/sbin/wbs-clock-list and two systemd units:
#   wbs-clock-list.path     runs the job when clock-list.words changes
#   wbs-clock-list.service  the job; it also runs again each time chrony starts, and one time at the start of the computer
# Remove it with uninstall-clock-list.sh. With no job the console only shows the clock in use (Part 1).
set -eu
data_folder="${1:-}"
[ -n "$data_folder" ] && [ -d "$data_folder" ] || { echo "give the data folder of the Audio Tap" >&2; exit 2; }
command -v chronyc >/dev/null || { echo "chrony is not installed: the clock list needs chrony" >&2; exit 1; }
here="$(cd "$(dirname "$0")" && pwd)"
install -m 0755 "$here/wbs-clock-list" /usr/local/sbin/wbs-clock-list
cat > /etc/systemd/system/wbs-clock-list.service <<UNIT
[Unit]
Description=Ward-Beck clock list: the order of the clock sources of chrony
After=chrony.service chronyd.service
PartOf=chrony.service chronyd.service

[Service]
Type=oneshot
RuntimeDirectory=wbs-clock-list
RuntimeDirectoryPreserve=yes
ExecStart=/usr/local/sbin/wbs-clock-list "$data_folder/clock-list.words"

[Install]
WantedBy=multi-user.target chrony.service chronyd.service
UNIT
cat > /etc/systemd/system/wbs-clock-list.path <<UNIT
[Unit]
Description=Ward-Beck clock list: the words of the Audio Tap changed

[Path]
PathChanged=$data_folder/clock-list.words

[Install]
WantedBy=multi-user.target
UNIT
systemctl daemon-reload
systemctl enable --now wbs-clock-list.path wbs-clock-list.service
echo "the clock list is installed: FIRST and RETURN of the M319 now steer chrony"
