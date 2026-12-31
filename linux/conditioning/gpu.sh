# shellcheck shell=bash
# shellcheck disable=SC2034  # install.sh, which sources this file, reads the CONVERTER_GPU_ values
# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
# Which GPU (Graphics Processing Unit) of this computer the frame rate converter can use for MOTION
# (XTM.WBSps.ca#388). Sourced by install.sh. It only looks; it changes nothing.

# The oldest CUDA (NVIDIA's GPU computing platform) compute capability the image has code for: 7.5, Turing. On an older
# GPU the converter stops at its first picture. From upstream's CMakeLists.txt, "75-real 86-real 89-real 89-virtual";
# the last one lets newer GPUs translate the code for themselves. Look there again when the image in compose.yml changes.
CONVERTER_GPU_MINIMUM=7.5

# Why: a compute capability is two whole numbers, so 12.0 is more than 7.5. Anything else ("[N/A]") is not supported.
# converter_gpu_supported <compute capability>
converter_gpu_supported() {
  local major=${1%%.*} minor=${1#*.}
  [[ "$1" =~ ^[0-9]+\.[0-9]+$ ]] || return 1
  [ "$major" -gt "${CONVERTER_GPU_MINIMUM%.*}" ] \
    || { [ "$major" -eq "${CONVERTER_GPU_MINIMUM%.*}" ] && [ "$minor" -ge "${CONVERTER_GPU_MINIMUM#*.}" ]; }
}

# Chooses the first supported GPU, in the order of nvidia-smi. Exit status 0: CONVERTER_GPU_IDENTIFIER and
# CONVERTER_GPU_NAME are set. Exit status 1: CONVERTER_GPU_REASON says in plain words why there is none.
converter_gpu_choose() {
  local listing capability identifier name found=""
  CONVERTER_GPU_IDENTIFIER=""; CONVERTER_GPU_NAME=""; CONVERTER_GPU_REASON=""
  if ! command -v nvidia-smi >/dev/null; then
    CONVERTER_GPU_REASON="no NVIDIA driver here (nvidia-smi not found)"; return 1
  fi
  if ! listing=$(nvidia-smi --query-gpu=compute_cap,uuid,name --format=csv,noheader 2>/dev/null); then
    CONVERTER_GPU_REASON="nvidia-smi does not tell the compute capability of a GPU (the NVIDIA driver does not run, or is too old)"; return 1
  fi
  while IFS=, read -r capability identifier name; do
    capability=${capability// /}; identifier=${identifier// /}; name=${name# }
    [ -n "$identifier" ] || continue
    found="${found:+$found; }$name has $capability"
    # the identifier goes into the compose file, so only the form that nvidia-smi gives is taken
    if converter_gpu_supported "$capability" && [[ "$identifier" =~ ^GPU-[0-9a-fA-F-]+$ ]]; then
      CONVERTER_GPU_IDENTIFIER=$identifier; CONVERTER_GPU_NAME=$name
      break
    fi
  done <<<"$listing"
  if [ -z "$CONVERTER_GPU_IDENTIFIER" ]; then
    CONVERTER_GPU_REASON="the converter needs an NVIDIA GPU of compute capability $CONVERTER_GPU_MINIMUM (Turing) or newer; ${found:-nvidia-smi lists none}"; return 1
  fi
  # Docker offers its "nvidia" device driver when it finds this program at its start (moby, daemon/devices_nvidia_linux.go)
  if ! command -v nvidia-container-runtime-hook >/dev/null; then
    CONVERTER_GPU_IDENTIFIER=""
    CONVERTER_GPU_REASON="the NVIDIA Container Toolkit is not installed (package nvidia-container-toolkit; restart Docker after it)"; return 1
  fi
}
