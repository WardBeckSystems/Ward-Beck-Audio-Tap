-- Type, genre and audience (EBUCore type). The term is in entry_term (field 'term'), and the system of an audience too
-- (field 'system'). The kinds are the names of the EBUCore elements.
CREATE TABLE content_type (
    entry_id INTEGER PRIMARY KEY REFERENCES entry(entry_id) ON DELETE CASCADE,
    kind     TEXT NOT NULL,
    level    TEXT,
    reason   TEXT,
    note     TEXT
) STRICT;
