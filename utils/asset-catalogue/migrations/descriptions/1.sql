-- Descriptions (EBUCore description). The texts are in entry_text (field 'description'), the type in entry_term, the dates
-- in entry_dates, and who wrote it in party (field 'attributor').
CREATE TABLE description (
    entry_id                     INTEGER PRIMARY KEY REFERENCES entry(entry_id) ON DELETE CASCADE,
    length                       INTEGER,
    geographical_scope           TEXT,
    geographical_exclusion_scope TEXT,
    note                         TEXT
) STRICT;
