-- Versions (EBUCore version): the label of the version. The type is in entry_term (field 'type'). What the asset is a
-- version of is a relation (isVersionOf), and is not kept a second time here.
CREATE TABLE version (
    entry_id INTEGER PRIMARY KEY REFERENCES entry(entry_id) ON DELETE CASCADE,
    language TEXT,
    label    TEXT NOT NULL
) STRICT;
