#!/bin/bash
# ==============================================================================
# Ward-Beck Systems - Stop CBC/Radio-Canada MXL (Media eXchange Layer) Demo Containers
# ==============================================================================
set -e

SCRIPT_FOLDER="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "${SCRIPT_FOLDER}"

echo "Stopping MXL demo containers..."
docker compose -f docker-compose.mxl-demo.yml down
echo "MXL demo containers stopped."
