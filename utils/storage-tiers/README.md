# Storage tiers

Recordings go from a fast disk to a slower or a removable one and come back, and their address finds them wherever they are
(WBSps.ca-Site-building-tools #148). The routes are in [HTTP-API.md](../../docs/HTTP-API.md#storage-tiers).

## What a move promises

1. **One complete checked copy is there at each moment.** The new one counts only after it was read back from the disk and has the
   SHA-256 of each file and the checksum of the audio. The old one goes only after the new one was read once more.
2. **A finished recording is never changed.** It is opened for reading, and copied byte for byte with its times and permissions.
3. **A crash loses nothing.** The catalogue knows how far each move was. The next start takes a complete set that has its name in
   the tier as it is, and copies everything else again from the start.
4. **What is not known counts as a no.** The old copy stays when the hold gate does not answer, when the disk cannot tell whether a program
   has the file open (network folders, and every system but Linux), and when anything about it changed.

The files of an asset are in one folder of the tier, `<UUID of the asset>/`, with their old names. All of them get their place in one
rename. A second folder `<UUID>-2/` is there when a sidecar changed between two moves: nothing is written over.

## What goes with a recording

`<name>.wav`, every `<name>.wav.*` beside it, and the command journal `<name>.edl.jsonl` when it is of this recording. A journal that names
another recording too is copied, and stays at the old place.

## Another kind of store

`Shelf` in `src/shelf.rs` is all that a move needs of a store. A folder is the only one. Another one is a new `Shelf` and a line in
`shelf_of`; the catalogue has a path for each place, so a store without paths also needs a form for its places. Which store, and what it
may cost, is for the owner to say. Nothing here talks to a network service.

## Limits

- `most_full_percent` cannot be kept on Windows: there it is `null`, and no old copy ever goes.
- An interrupted copy of a long recording starts again from its beginning.
- The scrubber of the asset ledger reads the folders in its settings. To have a tier checked, put its folder there. An old copy that was
  taken away on purpose is not told as missing.
- A test on a real full disk needs one: `STORAGE_TIERS_TEST_SMALL_DISK=<folder on an empty disk of 1 or 2 megabytes> cargo test
  -p wbs-storage-tiers a_real_full_disk -- --ignored`.
