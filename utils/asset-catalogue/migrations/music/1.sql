-- Tempo and key (WardBeckSystems/WBSps.ca-Site-building-tools#151). What a person declares is an entry like every other
-- value. What the Tap heard in the file is in a table of its own, so that it can never take the place of an entry.
CREATE TABLE music (
    entry_id  INTEGER PRIMARY KEY REFERENCES entry(entry_id) ON DELETE CASCADE,
    -- In beats per minute.
    tempo     REAL,
    -- The key as it was written ('F#', 'Gb'), and its first note as a number: 0 is C, 11 is B.
    tonic     TEXT,
    note      INTEGER CHECK (note BETWEEN 0 AND 11),
    mode      TEXT CHECK (mode IN ('major', 'minor')),
    remark    TEXT
) STRICT;

-- One row for each asset whose file was listened to. A value with no number was not heard; its reason says why.
CREATE TABLE music_heard (
    asset_uuid       TEXT PRIMARY KEY NOT NULL REFERENCES asset(uuid) ON DELETE CASCADE,
    -- The version of the way of working. A row of an older one is made again.
    version          INTEGER NOT NULL,
    heard_at         TEXT NOT NULL,
    -- How much of the file was heard, and whether that was all of it.
    seconds          REAL,
    is_whole         INTEGER,
    tempo            REAL,
    tempo_confidence REAL,
    tempo_reason     TEXT,
    note             INTEGER CHECK (note BETWEEN 0 AND 11),
    mode             TEXT CHECK (mode IN ('major', 'minor')),
    key_confidence   REAL,
    key_reason       TEXT,
    -- Why the file could not be listened to. NULL: it was.
    failure          TEXT
) STRICT, WITHOUT ROWID;
