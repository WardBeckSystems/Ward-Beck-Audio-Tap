#!/bin/bash
# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
#
# throwaway-obs.sh: a throwaway OBS (Open Broadcaster Software) Studio for the ignored tests of this crate
# (tests::real_obs) and of the host (host/tests/av_record_real.rs, the_key_records_sound_and_picture_together).
#
# It has a home folder, settings, a display and an obs-websocket port of its own. It reads and writes nothing of the
# OBS of the user: the environment is emptied, and the home and the configuration folder are in the folder given.
# The display is a private one of Xvfb (X virtual framebuffer), so nothing shows on the screen. It records MKV,
# 640 x 360, 25 pictures a second, with the x264 encoder, into <folder>/recordings.
#
# Usage:   apps/x-encode/tests/throwaway-obs.sh <folder> [port] [password]     (it runs until it is stopped: Ctrl-C)
# Then:    WBS_REAL_OBS=ws://127.0.0.1:<port> WBS_REAL_OBS_PASSWORD=<password> \
#            cargo test -p wbs-x-encode -- --ignored --exact tests::real_obs --nocapture
# Needs:   obs (with obs-websocket, a part of OBS 28 and later), xvfb-run. Linux.
# Stop:    end the obs process (not the xvfb-run above it): xvfb-run then removes its display.
# Reads:   nothing outside <folder>
# Writes:  <folder>/home (the settings), <folder>/recordings, <folder>/obs.log
set -euo pipefail

folder=${1:?usage: throwaway-obs.sh <folder> [port] [password]}
port=${2:-44655}
password=${3:-throwaway}
for program in obs xvfb-run; do
  command -v "$program" > /dev/null || { echo "throwaway-obs.sh: $program is not installed" >&2; exit 2; }
done
# OBS starts without its WebSocket server when the port is taken, and says so only in its log.
if command -v ss > /dev/null && ss -ltn | grep -q ":$port "; then
  echo "throwaway-obs.sh: port $port is in use: give another one" >&2
  exit 2
fi
mkdir -p "$folder"
folder=$(cd "$folder" && pwd)
settings="$folder/home/.config/obs-studio"
mkdir -p "$settings/basic/profiles/Throwaway" "$settings/plugin_config/obs-websocket" "$folder/runtime" "$folder/recordings"
chmod 700 "$folder/runtime"

# FirstRun: no wizard at the start.
printf '[General]\nFirstRun=true\nEnableAutoUpdates=false\n[BasicWindow]\nSysTrayEnabled=false\n' > "$settings/global.ini"
printf '[General]\nFirstRun=true\nEnableAutoUpdates=false\nConfirmOnExit=false\n[Basic]\nProfile=Throwaway\nProfileDir=Throwaway\nSceneCollection=Throwaway\nSceneCollectionFile=Throwaway\n[BasicWindow]\nSysTrayEnabled=false\nWarnBeforeStoppingRecord=false\n' > "$settings/user.ini"
# RecQuality is not "Stream" (Same as stream), or OBS cannot pause. MKV can be read while it grows.
printf '%s\n' "[General]" "Name=Throwaway" "[Output]" "Mode=Simple" "[SimpleOutput]" "FilePath=$folder/recordings" \
  "RecFormat2=mkv" "RecQuality=Small" "RecEncoder=x264" "StreamEncoder=x264" \
  "[Video]" "BaseCX=640" "BaseCY=360" "OutputCX=640" "OutputCY=360" "FPSType=1" "FPSInt=25" > "$settings/basic/profiles/Throwaway/basic.ini"
printf '{"alerts_enabled": false, "auth_required": true, "first_load": false, "server_enabled": true, "server_password": "%s", "server_port": %s}\n' "$password" "$port" > "$settings/plugin_config/obs-websocket/config.json"

echo "throwaway OBS: ws://127.0.0.1:$port, password $password, recordings in $folder/recordings, log $folder/obs.log"
cd "$folder"
# PULSE_SERVER names no server and the run-time folder is private: this OBS opens no sound device of the user.
environment=(
  "PATH=/usr/bin:/bin" "HOME=$folder/home" "XDG_CONFIG_HOME=$folder/home/.config" "XDG_DATA_HOME=$folder/home/.local/share"
  "XDG_CACHE_HOME=$folder/home/.cache" "XDG_RUNTIME_DIR=$folder/runtime" "PULSE_SERVER=unix:/nonexistent/pulse"
  "QT_QPA_PLATFORM=xcb" "LIBGL_ALWAYS_SOFTWARE=1" "LANG=C.UTF-8"
)
exec env -i "${environment[@]}" \
  xvfb-run -a -s "-screen 0 1280x720x24 -nolisten tcp" \
  obs --multi --disable-updater --disable-missing-files-check --profile Throwaway --collection Throwaway \
      --websocket_port "$port" --websocket_password "$password" > "$folder/obs.log" 2>&1
