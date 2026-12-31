-- The history of the technical and the rights tier, and of every privileged action. One row for each change, written in the
-- transaction of the change: neither is there without the other. It is not in the asset ledger, because that takes no
-- names, no values and no free text, and is another file.
CREATE TABLE change_record (
    record_id     INTEGER PRIMARY KEY AUTOINCREMENT,
    -- Not a foreign key, and neither is the entry: the history stays when they are gone.
    asset_uuid    TEXT NOT NULL,
    entry_id      INTEGER NOT NULL,
    data_type     TEXT NOT NULL,
    action        TEXT NOT NULL CHECK (action IN ('add', 'change', 'remove')),
    -- The first changed field of each changed tier: [{"tier": …, "field": …}].
    tiers         TEXT NOT NULL CHECK (json_valid(tiers)),
    -- The whole value before and after, as the interface has it. NULL: there was none, or there is none any more.
    old_value     TEXT CHECK (json_valid(old_value)),
    new_value     TEXT CHECK (json_valid(new_value)),
    -- The revision of the asset that has the change.
    revision      INTEGER NOT NULL,
    changed_at    TEXT NOT NULL,
    -- 'privileged': a person asked for it. 'program': a part of the Tap did it.
    authority     TEXT NOT NULL CHECK (authority IN ('privileged', 'program')),
    -- What the guard could tell of who asked, and the role that this has. NULL: a program.
    caller        TEXT,
    role          TEXT,
    -- What the caller says of itself, which nobody checked: the name of its window or its address, and the name in the source.
    client        TEXT,
    declared_name TEXT,
    source_kind   TEXT NOT NULL,
    reason        TEXT,
    CHECK ((authority = 'privileged') = (caller IS NOT NULL AND role IS NOT NULL AND reason IS NOT NULL))
) STRICT;
CREATE INDEX change_record_by_asset ON change_record(asset_uuid, record_id);
-- No statement of this program changes or removes a row, and a mistake in one cannot.
CREATE TRIGGER change_record_is_not_changed BEFORE UPDATE ON change_record BEGIN
    SELECT RAISE(ABORT, 'a record of the history is never changed');
END;
CREATE TRIGGER change_record_is_not_removed BEFORE DELETE ON change_record BEGIN
    SELECT RAISE(ABORT, 'a record of the history is never removed');
END;
