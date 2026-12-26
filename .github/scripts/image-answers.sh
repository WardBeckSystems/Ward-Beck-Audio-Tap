#!/usr/bin/env bash
# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
# The Tap in each image wbs-tap:<tag> answers /api/status; with the XTM (Ward-Beck XTM console; tag "site"), / is the XTM.
# Used by .github/workflows/docker.yml (jobs pull-request and build). Usage: bash image-answers.sh tap [site]
set -euo pipefail
[ "$#" -gt 0 ] || { echo "usage: image-answers.sh <tag> ..."; exit 2; }
for tag in "$@"; do
  docker image inspect "wbs-tap:$tag" > /dev/null 2>&1 || { echo "::error::no image wbs-tap:$tag"; exit 1; }
  docker run -d --name "tap-$tag" "wbs-tap:$tag"
  answered=
  for _ in $(seq 60); do
    docker exec "tap-$tag" curl -fsS -m 4 http://127.0.0.1:8467/api/status > "status-$tag.json" 2> /dev/null && answered=1 && break
    sleep 1
  done
  if [ -z "$answered" ]; then echo "::error::the Tap in wbs-tap:$tag does not answer /api/status"; docker logs "tap-$tag" | tail -50; exit 1; fi
  echo "✔ wbs-tap:$tag /api/status: $(head -c 200 "status-$tag.json")"
  if [ "$tag" = site ]; then
    # To a file first: grep -q ends at its first match, curl then fails to write the rest of the page, and pipefail takes that failure.
    docker exec "tap-$tag" curl -fsS -m 4 http://127.0.0.1:8467/ > "page-$tag.html" || { echo "::error::/ of wbs-tap:$tag does not answer"; docker logs "tap-$tag" | tail -50; exit 1; }
    grep -q 'type="module"' "page-$tag.html" || { echo "::error::/ of wbs-tap:$tag is not the XTM"; head -c 600 "page-$tag.html"; exit 1; }
    echo "✔ wbs-tap:$tag / is the XTM"
  fi
  docker rm -f "tap-$tag" > /dev/null
done
