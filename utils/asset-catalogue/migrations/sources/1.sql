-- Sources (EBUCore dc:source): what the asset was made from, as text. A link to another asset is a relation (#183).
CREATE TABLE source_statement (
    entry_id INTEGER PRIMARY KEY REFERENCES entry(entry_id) ON DELETE CASCADE,
    language TEXT,
    content  TEXT NOT NULL
) STRICT;
