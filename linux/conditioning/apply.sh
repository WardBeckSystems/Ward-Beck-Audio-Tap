#!/bin/sh
# Restart one of the CONDITIONING functions so that it takes the settings it reads only at its start
# (XTM.WBSps.ca#200). The Audio Tap runs this as WBS_CONDITIONING_APPLY:
#
#   apply.sh color-corrector       with CC_SIMD and CC_READ_OFFSET_GRAINS in the environment
#   apply.sh frame-rate-converter  (it keeps its own settings file: a restart is enough)
#
# The corrector's two values are kept in .env beside compose.yml, so a later `docker compose up` keeps them.
# compose.gpu.yml (MOTION on a GPU (Graphics Processing Unit), XTM.WBSps.ca#388) counts when the installer put it here.
# WBS_CONDITIONING_COMPOSE names other compose files (separated by ":"), for an install with its own additions.
set -eu
here=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
compose_files="$here/compose.yml"
[ ! -f "$here/compose.gpu.yml" ] || compose_files="$compose_files:$here/compose.gpu.yml"
export COMPOSE_FILE="${WBS_CONDITIONING_COMPOSE:-$compose_files}"
case "${1:-}" in
  color-corrector)
    case "${CC_SIMD:?}" in auto | avx512 | avx512vl | avx2 | scalar) ;; *) echo "CC_SIMD: $CC_SIMD is not known" >&2; exit 2 ;; esac
    case "${CC_READ_OFFSET_GRAINS:?}" in *[!0-9]*) echo "CC_READ_OFFSET_GRAINS is not a number" >&2; exit 2 ;; esac
    printf 'CC_SIMD=%s\nCC_READ_OFFSET_GRAINS=%s\n' "$CC_SIMD" "$CC_READ_OFFSET_GRAINS" > "$here/.env"
    docker compose --project-directory "$here" up -d --force-recreate color-corrector
    ;;
  frame-rate-converter)
    docker compose --project-directory "$here" restart frame-rate-converter
    ;;
  *)
    echo "apply.sh color-corrector | frame-rate-converter" >&2
    exit 2
    ;;
esac
