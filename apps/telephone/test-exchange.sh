#!/usr/bin/env bash
# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
# Runs the module's test against the test exchange of utils/telephone (Asterisk in docker, no port published),
# then removes the container. Needs docker.
# Usage: bash apps/telephone/test-exchange.sh
set -euo pipefail
cd "$(dirname "$0")"
name="wbs-phone-test-exchange-$$"
docker build -q -t wbs-telephone-test-exchange ../../utils/telephone/test-exchange >/dev/null
docker run -d --name "$name" wbs-telephone-test-exchange >/dev/null
trap 'docker rm -f "$name" >/dev/null' EXIT
address=$(docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$name")
sleep 3
WBS_TEST_EXCHANGE="$address:5060" WBS_TEST_EXCHANGE_CONTAINER="$name" \
  cargo test -j 4 -p wbs-phone --test exchange -- --ignored --nocapture "$@"
