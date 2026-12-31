-- The storage tiers (WardBeckSystems/WBSps.ca-Site-building-tools#148): where recordings can be kept, which state goes where,
-- and every move. There is no tier until a person makes one.
CREATE TABLE storage_tier (
    -- The UUID (Universally Unique Identifier) that is in the mark in its folder, so that an empty mount point is not taken for it.
    identifier        TEXT PRIMARY KEY NOT NULL CHECK (length(identifier) = 36),
    name              TEXT NOT NULL UNIQUE,
    speed             TEXT NOT NULL CHECK (speed IN ('hot', 'warm', 'cold')),
    folder            TEXT NOT NULL UNIQUE,
    -- 0: a disk or a network folder that is not always connected.
    always_there      INTEGER NOT NULL CHECK (always_there IN (0, 1)),
    -- How full a move may make the disk. NULL: a person said that there is no limit.
    most_full_percent INTEGER CHECK (most_full_percent BETWEEN 1 AND 100)
) STRICT, WITHOUT ROWID;

-- The tier for the assets in a state. A state without a row stays where it is.
CREATE TABLE storage_tier_rule (
    state           TEXT PRIMARY KEY NOT NULL,
    tier_identifier TEXT NOT NULL REFERENCES storage_tier(identifier) ON DELETE CASCADE
) STRICT, WITHOUT ROWID;

-- Whether an old copy is taken away after a move. No row: it stays.
CREATE TABLE storage_tier_setting (
    only_one        INTEGER PRIMARY KEY CHECK (only_one = 1),
    takes_old_away  INTEGER NOT NULL CHECK (takes_old_away IN (0, 1))
) STRICT;

CREATE TABLE storage_move (
    identifier      TEXT PRIMARY KEY NOT NULL CHECK (length(identifier) = 36),
    asset_uuid      TEXT NOT NULL REFERENCES asset(uuid) ON DELETE CASCADE,
    -- Not a foreign key: the history stays when the tier is removed.
    tier_identifier TEXT NOT NULL,
    purpose         TEXT NOT NULL CHECK (purpose IN ('request', 'lifecycle', 'recall')),
    -- copying: nothing of it is in the catalogue. copied: the checked copy is. removing: the old copy is being taken away.
    state           TEXT NOT NULL CHECK (state IN ('queued', 'copying', 'copied', 'removing', 'done', 'failed', 'refused', 'cancelled')),
    from_path       TEXT,
    to_path         TEXT,
    -- The files that were copied and checked, as a JSON (JavaScript Object Notation) list.
    files           TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(files)),
    -- Why it failed or was refused.
    message         TEXT,
    -- What became of the old copy.
    old_copy        TEXT,
    asked_at        TEXT NOT NULL,
    changed_at      TEXT NOT NULL
) STRICT, WITHOUT ROWID;
-- One move of an asset at a time.
CREATE UNIQUE INDEX storage_move_is_alone ON storage_move(asset_uuid) WHERE state IN ('queued', 'copying', 'copied', 'removing');
CREATE INDEX storage_move_by_time ON storage_move(asked_at);
