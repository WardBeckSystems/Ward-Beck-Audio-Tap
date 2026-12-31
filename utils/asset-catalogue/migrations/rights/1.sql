-- Rights (EBUCore rights). The texts are in entry_text (fields 'text', 'copyright_statement', 'exploitation_issues' and
-- 'disclaimer'), the type and the territories in entry_term (fields 'type', 'territory 0', 'territory 1' …), and the dates
-- in entry_dates.
CREATE TABLE rights (
    entry_id                INTEGER PRIMARY KEY REFERENCES entry(entry_id) ON DELETE CASCADE,
    -- The rightsID, by which a publication names the rights that allow it.
    rights_id               TEXT NOT NULL,
    link                    TEXT,
    clearance_flag          INTEGER,
    processing_restriction  INTEGER,
    processing_restrictions TEXT,
    -- The formats that the rights are for, with a space between two.
    format_ids              TEXT,
    note                    TEXT,
    -- 1: somebody declared that these rights may be in a document.
    may_leave               INTEGER NOT NULL
) STRICT;
CREATE INDEX rights_by_identifier ON rights(rights_id);

CREATE TABLE rights_holder (
    entry_id     INTEGER NOT NULL REFERENCES entry(entry_id) ON DELETE CASCADE,
    position     INTEGER NOT NULL,
    organisation TEXT,
    person       TEXT,
    link         TEXT,
    -- 1: somebody declared that the name of the person may be in a document.
    may_leave    INTEGER NOT NULL,
    PRIMARY KEY (entry_id, position),
    CHECK ((organisation IS NULL) <> (person IS NULL))
) STRICT, WITHOUT ROWID;
