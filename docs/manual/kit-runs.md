<!-- Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). -->
# IP Plant Kit: outside install runs

The record of the install test in [kit.html](kit.html) (XTM.WBSps.ca#11). Each run is one engineer from outside the
team, on a clean Linux machine they choose, with only the link to `kit.html`. Nobody helps during the run.

**Done when:** five runs here, each under 15 minutes, with a fix recorded for every stuck point.

## The rules

1. Each person runs `bash kit-test.sh` (the person mode, not `--check`) and sends the report it writes.
2. Read the report. Fix every place they got stuck (script, installer or manual). Cut a nightly.
3. A run counts only on a build that has all the earlier fixes in it.
4. A network with no multicast is not "stuck": steps 6-7 fail on the network, not on the install. Write
   "network" in the Result column. The run counts if every other step passed in under 15 minutes
   (see `kit.html#network`).

## The runs

| # | Date | Role (no names) | Distro (report `OS`) | Tap version (report `TAP`) | Minutes | Result (pass / stuck / network) | Where they got stuck | Fix and its commit |
|---|------|-----------------|----------------------|----------------------------|---------|---------------------------------|----------------------|--------------------|
