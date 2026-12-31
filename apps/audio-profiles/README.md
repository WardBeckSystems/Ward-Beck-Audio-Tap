<!-- Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). -->
# audio-profiles: the loudness of finished recordings, measured in the background

MATCH of the recording players needs the loudness of a recording, and this plugin stores it
(WardBeckSystems/WBSps.ca-Site-building-tools#146). [utils/audio-profile](../../utils/audio-profile/README.md) measures. The
routes are in [docs/HTTP-API.md](../../docs/HTTP-API.md).

**What is measured.** One minute after the start and then each minute, one thread looks into the folders of SPROCKETS and the
stores of IMPORT (`WBS_IMPORT_STORES`). SPROCKETS and IMPORT write the checksum of the audio in `<name>.wav.json` last of all, so
a new or changed file with a checksum is finished, and goes into the queue. A file that was finished before the first start of
this plugin is old: it is counted, and measured when somebody asks. A file with no checksum too.

**What else happens to a finished recording.** The same look is how the host learns that SPROCKETS or IMPORT closed a file
(docs/PAM-DESIGN.md, section 8). Each recording that was finished after the first start is registered in the asset catalogue
(`POST /api/catalogue/unregistered`) and its peak files, picture and listening proxy are queued (`POST /api/proxies`), when no
take is recorded. A part that does not run is left out. A part that fails is asked again at the next look; `to_tell` in the
status counts the recordings that wait. Older recordings are registered when a person asks (the list of unregistered files).

**When it waits.** While SPROCKETS records, also a take with picture; while other programs use 75 % or more of the processors
(Linux only); and while SPROCKETS does not answer. It looks every 3 seconds, in the middle of a file too, and goes on where it was.
A capture that is armed and waits for its time does not count as a take. A recorder that never stops leaves no time to measure.

**One time for each audio.** The profile has the name of the checksum, so a renamed file, a copy and a restart need no new
measurement. A new version of the measuring engine does. A stop of the Tap loses the measurement that runs, not the queue
(`audio-profile-queue.json` beside the log).

**What fails** is in `?list=1` with its reason: no WAVE file, or audio that is not the audio on record (another checksum: changed,
or cut short). No profile is stored then. It is tried again when the file changes or somebody asks. Silence is no failure: its
profile says that it has no loudness, and MATCH tells it.

The deliveries (`apps/delivery`) measure the file that they rendered themselves. They do not read these profiles.

Tests: `cargo test -p wbs-audio-profiles`. The recording above 4 gigabytes is ignored there:
`cargo test --release -p wbs-audio-profiles -- --ignored`.
