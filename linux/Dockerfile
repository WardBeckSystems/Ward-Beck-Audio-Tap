# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
# WARD BECK TAP — virtual patchbay, VU bridge, MXL ring buffers and AoIP listener.
#
# The TAP drives the HOST's audio server, so the container must share it:
# host networking (multicast + :8467), the host's PipeWire/Pulse sockets,
# /dev/shm/mxl and /dev/snd. The D-Bus system socket (Avahi) is opt-in: docker-compose.avahi.yml.
# See docker-compose.yml and docs/deploy/linux-docker.md.
#
# Builds natively for whatever platform the builder targets (linux/amd64, linux/arm64);
# CI builds each on a runner of its own kind. Needs the repo plus the core/, SUB MODULE - SUB MODULE - Generators/ and SUB MODULE - SUB MODULE - PTP/ submodules:
#   git submodule update --init core Generators PTP Watermark modules && git submodule update --init --recursive modules/COMS.WBSps.ca && docker build -f linux/Dockerfile -t ward-beck-audio-tap .

# ---- build: the Rust daemon ----
FROM rust:1-slim-bookworm AS build
# g++ and cmake: the Opus codec builds its C library (opus-codec). ALSA headers: LOGIC's MIDI in / out (midir). libudev: the Stream Deck driver (hidapi).
RUN apt-get update && apt-get install -y --no-install-recommends g++ make cmake libasound2-dev libudev-dev pkg-config libclang-dev && rm -rf /var/lib/apt/lists/*
WORKDIR /src
# The crate depends on SUB MODULE - SUB MODULE - Generators/rust (path dependency, crate wbs-generators),
# whose license-file is SUB MODULE - SUB MODULE - Generators/LICENSE.
# Build context is the repo root: the workspace (host, core, apps, utils) and its submodule crates.
COPY Cargo.toml Cargo.lock LICENSE ./
COPY ["SUB MODULE - SUB MODULE - Generators/LICENSE", "./SUB MODULE - SUB MODULE - Generators/LICENSE"]
COPY ["SUB MODULE - SUB MODULE - Generators/rust", "./SUB MODULE - SUB MODULE - Generators/rust"]
# The APK PTP sniffer (path dependency apkaudio-ptp).
COPY ["SUB MODULE - SUB MODULE - PTP/SRC", "./SUB MODULE - SUB MODULE - PTP/SRC"]
# The Ward-Beck Watermark decoders (crate wbs-watermark, its decoder side only).
COPY ["SUB MODULE - SUB MODULE - Watermark/Cargo.toml", "SUB MODULE - SUB MODULE - Watermark/LICENSE", "./SUB MODULE - SUB MODULE - Watermark/"]
COPY ["SUB MODULE - SUB MODULE - Watermark/src", "./SUB MODULE - SUB MODULE - Watermark/src"]
COPY ["SUB MODULE - SUB MODULE - Watermark/xtask", "./SUB MODULE - SUB MODULE - Watermark/xtask"]
# the MXL reader and writer's SDK bindings (apps/mxl-sdk): the official SDK's Rust crates and C headers
COPY ["SUB MODULE - SUB MODULE - MXL-SDK/LICENSE.txt", "./SUB MODULE - SUB MODULE - MXL-SDK/LICENSE.txt"]
COPY ["SUB MODULE - SUB MODULE - MXL-SDK/rust", "./SUB MODULE - SUB MODULE - MXL-SDK/rust"]
COPY ["SUB MODULE - SUB MODULE - MXL-SDK/lib/include", "./SUB MODULE - SUB MODULE - MXL-SDK/lib/include"]
COPY host ./host
# the plugin contract, the shared utilities and their tables (wbs-common reads the tables at compile time, Tap #83)
COPY ["SUB MODULE - core", "./SUB MODULE - core"]
COPY apps ./apps
# the XTM modules' plugins (each repo's rust/, beside its face)
COPY modules ./modules
COPY utils ./utils
# not --locked: Cargo.lock is resolved inside the WBSps.ca checkout, where .cargo/config.toml patches Plugin-Core
# and the module crates to local paths; here they come from git, as release.yml builds them
RUN cargo build --release \
 && strip target/release/ward-beck-audio-tap

# ---- runtime ----
FROM debian:bookworm-slim AS tap

LABEL org.opencontainers.image.title="WARD BECK TAP" \
      org.opencontainers.image.description="Ward-Beck Systems audio tap: virtual patchbay, VU bridge, EBU DMF / MXL ring buffers, SAP/SIP/PTP AoIP listener" \
      org.opencontainers.image.vendor="Ward-Beck Systems (Ward-Beck.com - Ward-Beck.ca)" \
      org.opencontainers.image.licenses="Apache-2.0" \
      org.opencontainers.image.source="https://github.com/WardBeckSystems/Ward-Beck-Audio-Tap"

# pactl/parec/pacat (pulseaudio-utils), pw-dump/pw-metadata (pipewire-bin), wpctl (wireplumber),
# amixer/aplay (alsa-utils), avahi-browse (avahi-utils), ip (iproute2), curl (healthcheck),
# gst-launch-1.0 + the RTP / UDP elements (gstreamer1.0-*): the ipMXL-67-30-gst streamer.
RUN apt-get update \
 && apt-get install -y --no-install-recommends \
      libasound2 libudev1 pulseaudio-utils pipewire-bin wireplumber alsa-utils avahi-utils iproute2 procps curl ca-certificates \
      gstreamer1.0-tools gstreamer1.0-plugins-base gstreamer1.0-plugins-good \
 && rm -rf /var/lib/apt/lists/* /usr/share/doc/* /usr/share/man/*

# Non-root default user. UID/GID 1000 matches the first desktop user on most distros;
# compose overrides it with `user: ${UID}:${GID}` so the host audio sockets accept it.
RUN groupadd -g 1000 tap \
 && useradd -u 1000 -g 1000 -G audio -M -d /nonexistent -s /usr/sbin/nologin tap \
 && install -d -o 1000 -g 1000 -m 0700 /run/user/1000

COPY --from=build /src/target/release/ward-beck-audio-tap /usr/local/bin/ward-beck-audio-tap
COPY LICENSE README.md /opt/wbs-tap/

# Headless: never try to open a browser inside the container.
# WBS_PROFILE: the install profile (listen | local | full | lab; docs/INSTALL-PROFILES.md §2). A container has no
# installer to ask, so it is listen unless `docker run -e WBS_PROFILE=full` (or compose) says otherwise. The Tap reads
# --profile > WBS_PROFILE > tap.json.
ENV WBS_NO_BROWSER=1 \
    WBS_PROFILE=listen \
    WBS_PORT=8467 \
    XDG_RUNTIME_DIR=/run/user/1000

USER 1000:1000
EXPOSE 8467
# The daemon binds 127.0.0.1 only, so the probe runs inside the container's network namespace.
HEALTHCHECK --interval=30s --timeout=5s --start-period=20s --retries=3 \
  CMD curl -fsS -o /dev/null --max-time 4 "http://127.0.0.1:${WBS_PORT:-8467}/api/status" || exit 1

ENTRYPOINT ["/usr/local/bin/ward-beck-audio-tap", "--no-browser"]

# ---- with the XTM ("Tap with benefits", :site): `--target site` with a built site/ in the context (docker.yml builds
# it from XTM_REF with .github/actions/build-site). http://localhost:8467/ is then the XTM, /tap the Tap page.
FROM tap AS site
COPY --chown=1000:1000 site /opt/wbs-tap/site
ENV WBS_SITE=/opt/wbs-tap/site

# ---- the default target: the Tap alone ----
FROM tap
