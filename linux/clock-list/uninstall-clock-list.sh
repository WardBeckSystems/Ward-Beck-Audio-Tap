#!/bin/sh
# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
# Removes the root job of the clock list, and gives chrony its own choice back (no source held, none preferred).
#
# Usage: sudo linux/clock-list/uninstall-clock-list.sh
set -u
systemctl disable --now wbs-clock-list.path wbs-clock-list.service 2>/dev/null
empty="$(mktemp)"
[ -x /usr/local/sbin/wbs-clock-list ] && WBS_CLOCK_LIST_READY="$(mktemp -u)" /usr/local/sbin/wbs-clock-list "$empty"
rm -f "$empty" /usr/local/sbin/wbs-clock-list /etc/systemd/system/wbs-clock-list.path /etc/systemd/system/wbs-clock-list.service
rm -rf /run/wbs-clock-list
systemctl daemon-reload
echo "the clock list is removed: chrony chooses its source by itself again"
