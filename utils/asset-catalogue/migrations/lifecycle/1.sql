-- The states of an asset (WardBeckSystems/WBSps.ca-Site-building-tools#153). Each change is an entry that stays: the last one
-- is the state now. Who changed it is the source of the entry, and when is its changed_at.
CREATE TABLE lifecycle_change (
    entry_id   INTEGER PRIMARY KEY REFERENCES entry(entry_id) ON DELETE CASCADE,
    number     INTEGER NOT NULL CHECK (number >= 1),
    -- NULL: nobody had declared a state.
    from_state TEXT,
    state      TEXT NOT NULL CHECK (state IN ('ingested', 'in_cut', 'approved', 'purge_candidate', 'archived')),
    why        TEXT NOT NULL
) STRICT;
CREATE INDEX lifecycle_change_by_state ON lifecycle_change(state);
CREATE TRIGGER lifecycle_change_stays BEFORE DELETE ON lifecycle_change BEGIN SELECT RAISE(ABORT, 'a change of state stays in the history'); END;
CREATE TRIGGER lifecycle_change_is_not_changed BEFORE UPDATE ON lifecycle_change BEGIN SELECT RAISE(ABORT, 'a change of state stays in the history'); END;
