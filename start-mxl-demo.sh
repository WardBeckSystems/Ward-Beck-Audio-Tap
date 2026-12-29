#!/bin/bash
# ==============================================================================
# Ward-Beck Systems - CBC/Radio-Canada MXL (Media eXchange Layer) Hands-on Demo Launcher
# ==============================================================================
set -e

SCRIPT_FOLDER="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
DOMAIN_FOLDER="/dev/shm/mxl/domain_1"
CLIPS_FOLDER="${SCRIPT_FOLDER}/SUB MODULE - SUB MODULE - mxl-hands-on/docker/exercise-4/data/Clips"

# The containers bind /dev/shm/mxl. Another user of this machine may have made it first, with links that lead a write
# anywhere: it is used only when it is a real folder of this user (or of root) that others cannot write.
mkdir -m 755 /dev/shm/mxl 2>/dev/null || true
MXL_OWNER="$(stat -c '%u' /dev/shm/mxl)"
if [ -L /dev/shm/mxl ] || [ ! -d /dev/shm/mxl ] || { [ "${MXL_OWNER}" != "$(id -u)" ] && [ "${MXL_OWNER}" != 0 ]; }; then
    echo "!! /dev/shm/mxl belongs to another user: not used" >&2
    exit 1
fi
if [ "${MXL_OWNER}" = "$(id -u)" ]; then
    chmod go-w /dev/shm/mxl
elif [ -n "$(find /dev/shm/mxl -maxdepth 0 -perm -0002)" ]; then
    echo "!! /dev/shm/mxl can be written by every user: not used" >&2
    exit 1
fi

# The Tap's POWER makes the domain and puts the clip in place before it runs this script (apps/cbc/src/domain.rs,
# Tap #11: it also fetches the clip in an installed lab/ folder). Run alone, the script does the same from the submodule.
if [ ! -f "${DOMAIN_FOLDER}/domain_def.json" ]; then
    echo "=== Initializing MXL Shared-Memory Domain ==="
    mkdir -p "${DOMAIN_FOLDER}"
    cp "${SCRIPT_FOLDER}/SUB MODULE - SUB MODULE - mxl-hands-on/docker/exercise-4/domain_def.json" "${DOMAIN_FOLDER}/"
fi

mkdir -p "${CLIPS_FOLDER}"
if [ ! -f "${CLIPS_FOLDER}/sizzle.ts" ] && [ -f "${SCRIPT_FOLDER}/SUB MODULE - SUB MODULE - mxl-hands-on/build-images/sizzle.ts" ]; then
    echo "Copying demo sizzle clip..."
    cp "${SCRIPT_FOLDER}/SUB MODULE - SUB MODULE - mxl-hands-on/build-images/sizzle.ts" "${CLIPS_FOLDER}/sizzle.ts"
fi

echo "=== Starting MXL Demo Containers ==="
cd "${SCRIPT_FOLDER}"
mkdir -p /dev/shm/mxl/domain-wbs-test-signals
# each application on its own (the TAP's POWER, user 2026-12-11: "i cant run them"): an image that cannot be pulled
# (a registry down) stops only its own application, not the rest
COMPOSE="docker compose -f docker-compose.mxl-demo.yml"
$COMPOSE pull --ignore-pull-failures || true
started=0
for service in test-generator file-player mxl-info-gui mediamtx mxl2webrtc; do
    if $COMPOSE up -d --no-deps "$service"; then started=$((started + 1)); else echo "!! $service did not start"; fi
done
[ "$started" -gt 0 ] || { echo "nothing started"; exit 1; }

echo ""
echo "=================================================================="
echo "  MXL Ecosystem Demo is Running!"
echo "=================================================================="
echo "  - Tone & Video Generator:      http://localhost:9600"
echo "  - WebRTC Player (Receiver Demo): http://localhost:9601"
echo "  - File / Clip Player:          http://localhost:9602"
echo "  - MXL Domain Info GUI:         http://localhost:9699"
echo "  - Ward-Beck Audio Tap:         http://localhost:8467"
echo "=================================================================="
echo "Tip: Open http://localhost:9600 to start the tone generator or"
echo "     http://localhost:9602 to start playing sizzle.ts."
echo "     Then open http://localhost:9601 to view and hear the receiver!"
echo "=================================================================="
