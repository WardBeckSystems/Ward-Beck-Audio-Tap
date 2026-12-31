-- People and organisations (EBUCore creator, contributor and publisher).
CREATE TABLE person (
    entry_id INTEGER PRIMARY KEY REFERENCES entry(entry_id) ON DELETE CASCADE,
    kind     TEXT NOT NULL CHECK (kind IN ('creator', 'contributor', 'publisher'))
) STRICT;

-- One person, group or organisation, for any field of any data type: also who wrote a tag or a description. The names are
-- in entry_text, and their types, the roles and the type of the party in entry_term, each under a field that starts with
-- the name of this field.
CREATE TABLE party (
    entry_id INTEGER NOT NULL REFERENCES entry(entry_id) ON DELETE CASCADE,
    field    TEXT NOT NULL,
    who      TEXT NOT NULL CHECK (who IN ('person', 'organisation')),
    link     TEXT,
    -- 1: the person agreed to be named in documents and files. 0: nobody declared that, and the name stays here.
    agreed   INTEGER NOT NULL CHECK (agreed IN (0, 1)),
    PRIMARY KEY (entry_id, field)
) STRICT, WITHOUT ROWID;
