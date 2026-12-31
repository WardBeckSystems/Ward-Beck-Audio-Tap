-- Titles (EBUCore title and alternativeTitle). The titles themselves are in entry_text (field 'title'), the type and the
-- status in entry_term, and the dates in entry_dates.
CREATE TABLE title (
    entry_id                     INTEGER PRIMARY KEY REFERENCES entry(entry_id) ON DELETE CASCADE,
    kind                         TEXT NOT NULL CHECK (kind IN ('main', 'alternative')),
    length                       INTEGER,
    geographical_scope           TEXT,
    geographical_exclusion_scope TEXT,
    note                         TEXT
) STRICT;
