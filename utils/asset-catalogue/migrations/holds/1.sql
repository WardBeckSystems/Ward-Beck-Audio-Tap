-- The holds on assets (WardBeckSystems/WBSps.ca-Site-building-tools#153). A hold is two entries that stay: one when it is
-- placed and one when it is lifted. It is active while the second one is not there.
CREATE TABLE hold_event (
    entry_id  INTEGER PRIMARY KEY REFERENCES entry(entry_id) ON DELETE CASCADE,
    hold_uuid TEXT NOT NULL CHECK (length(hold_uuid) = 36),
    event     TEXT NOT NULL CHECK (event IN ('placed', 'lifted')),
    why       TEXT NOT NULL,
    UNIQUE (hold_uuid, event)
) STRICT;
CREATE TRIGGER hold_event_stays BEFORE DELETE ON hold_event BEGIN SELECT RAISE(ABORT, 'a hold stays in the history'); END;
CREATE TRIGGER hold_event_is_not_changed BEFORE UPDATE ON hold_event BEGIN SELECT RAISE(ABORT, 'a hold stays in the history'); END;
-- Where the files of the held assets were seen, and what the last look found. It is apart from asset_file, which forgets a
-- place as soon as another asset is there.
CREATE TABLE held_file (
    asset_uuid TEXT NOT NULL REFERENCES asset(uuid),
    path       TEXT NOT NULL,
    noted_at   TEXT NOT NULL,
    -- NULL: nobody looked yet.
    outcome    TEXT CHECK (outcome IN ('there', 'missing', 'folder_absent', 'replaced', 'unreadable')),
    -- When the outcome became what it is.
    since      TEXT,
    checked_at TEXT,
    PRIMARY KEY (asset_uuid, path)
) STRICT, WITHOUT ROWID;
CREATE INDEX held_file_by_path ON held_file(path);
-- A hold follows what a file says that it was made from, also when a person removed the relation.
CREATE INDEX asset_by_source ON asset(source_uuid);
