#!/bin/bash
# ==============================================================================
# Ward-Beck Systems - CBC/Radio-Canada MXL Hands-on Demo Launcher
# ==============================================================================
set -e

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
DOMAIN_DIR="/dev/shm/mxl/domain_1"
CLIPS_DIR="${SCRIPT_DIR}/mxl-hands-on/docker/exercise-4/data/Clips"

# The Tap's POWER makes the domain and puts the clip in place before it runs this script (apps/cbc/src/domain.rs,
# Tap #11: it also fetches the clip in an installed lab/ folder). Run alone, the script does the same from the submodule.
if [ ! -f "${DOMAIN_DIR}/domain_def.json" ]; then
    echo "=== Initializing MXL Shared-Memory Domain ==="
    mkdir -p "${DOMAIN_DIR}"
    cp "${SCRIPT_DIR}/mxl-hands-on/docker/exercise-4/domain_def.json" "${DOMAIN_DIR}/"
fi

mkdir -p "${CLIPS_DIR}"
if [ ! -f "${CLIPS_DIR}/sizzle.ts" ] && [ -f "${SCRIPT_DIR}/mxl-hands-on/build-images/sizzle.ts" ]; then
    echo "Copying demo sizzle clip..."
    cp "${SCRIPT_DIR}/mxl-hands-on/build-images/sizzle.ts" "${CLIPS_DIR}/sizzle.ts"
fi

echo "=== Starting MXL Demo Containers ==="
cd "${SCRIPT_DIR}"
mkdir -p /dev/shm/mxl/domain-wbs-test-signals
# each application on its own (the TAP's POWER, user 2026-12-11: "i cant run them"): an image that cannot be pulled
# (a registry down) stops only its own application, not the rest
COMPOSE="docker compose -f docker-compose.mxl-demo.yml"
$COMPOSE pull --ignore-pull-failures || true
started=0
for svc in test-generator file-player mxl-info-gui mediamtx mxl2webrtc; do
    if $COMPOSE up -d --no-deps "$svc"; then started=$((started + 1)); else echo "!! $svc did not start"; fi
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
echo "  - Ward-Beck Audio Tab:         http://localhost:8467"
echo "=================================================================="
echo "Tip: Open http://localhost:9600 to start the tone generator or"
echo "     http://localhost:9602 to start playing sizzle.ts."
echo "     Then open http://localhost:9601 to view and hear the receiver!"
echo "=================================================================="
