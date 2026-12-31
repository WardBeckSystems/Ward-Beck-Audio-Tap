#!/usr/bin/env bash
# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
# Builds the test exchange, runs the telephone line tests against it, and removes the container. Needs docker.
# No port is published: the exchange is reached on the container's own address.
# Usage: bash utils/telephone/test-exchange/run.sh
set -euo pipefail
cd "$(dirname "$0")"
name="wbs-telephone-test-exchange-$$"
docker build -q -t wbs-telephone-test-exchange . >/dev/null
docker run -d --name "$name" wbs-telephone-test-exchange >/dev/null
trap 'docker rm -f "$name" >/dev/null' EXIT
address=$(docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$name")
sleep 3
# the certificate authority of this exchange, for the secure lines to trust
authority=$(mktemp)
trap 'docker rm -f "$name" >/dev/null; rm -f "$authority"' EXIT
docker exec "$name" cat /etc/asterisk/keys/authority.pem > "$authority"
WBS_TEST_EXCHANGE="$address:5060" WBS_TEST_EXCHANGE_CONTAINER="$name" WBS_TEST_EXCHANGE_AUTHORITY="$authority" \
  cargo test --manifest-path ../Cargo.toml --test exchange -- --ignored --test-threads=1 "$@"
