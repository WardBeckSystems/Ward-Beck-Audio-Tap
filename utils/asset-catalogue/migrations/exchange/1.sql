-- Who provides the documents of this catalogue (EBUCore metadataProvider). There is one or none.
CREATE TABLE metadata_provider (
    only_one     INTEGER PRIMARY KEY CHECK (only_one = 1),
    organisation TEXT,
    person       TEXT,
    link         TEXT,
    -- 1: the person declared that the name may be in a document.
    may_leave    INTEGER NOT NULL,
    CHECK ((organisation IS NULL) <> (person IS NULL))
) STRICT;
