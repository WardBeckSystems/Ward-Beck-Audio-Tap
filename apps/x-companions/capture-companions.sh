#!/usr/bin/env bash
# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
# Captures every plugin of the Bitfocus Companion catalogue onto this computer, with its credits.
# The optional step of the installer (install.sh --companions); it may be run again at any time.
#
#   bash capture-companions.sh            into the Tap's data folder
#   bash capture-companions.sh FOLDER     into FOLDER
#
# The plugins come from Bitfocus (developer.bitfocus.io), not from Ward-Beck; each keeps its own licence.
# FOLDER/library/CREDITS.md names every author. Needs Node 22 or later.
set -eu
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
FOLDER="${1:-$HOME/.local/share/ward-beck-audio-tap/companions}"
MANAGER="$HERE/manager.mjs"
[ -f "$MANAGER" ] || MANAGER="$HERE/node/manager.mjs"   # in the repository
NODE="${WBS_NODE:-$(command -v node || ls -d "$HOME"/.nvm/versions/node/*/bin/node 2>/dev/null | sort -V | tail -1 || true)}"
[ -n "$NODE" ] || { echo "✘ Node 22 or later is needed (https://nodejs.org)"; exit 1; }
mkdir -p "$FOLDER"
exec "$NODE" "$MANAGER" "$FOLDER" capture < /dev/null
