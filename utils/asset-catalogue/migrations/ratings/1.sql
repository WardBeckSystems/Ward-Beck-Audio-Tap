-- Ratings (EBUCore rating and audienceRating). The values are in entry_text (field 'value'), and the type, the format and
-- the regions in entry_term (fields 'type', 'format', 'region 0' …, 'exclusion_region 0' …).
CREATE TABLE rating (
    entry_id              INTEGER PRIMARY KEY REFERENCES entry(entry_id) ON DELETE CASCADE,
    -- 'score': how good somebody finds it. 'audience': for whom it is suitable. The two are never mixed.
    kind                  TEXT NOT NULL CHECK (kind IN ('score', 'audience')),
    link                  TEXT,
    scale_minimum         TEXT,
    scale_maximum         TEXT,
    provider_organisation TEXT,
    provider_person       TEXT,
    provider_link         TEXT,
    -- 1: somebody declared that the name of the person may be in a document.
    provider_may_leave    INTEGER NOT NULL,
    system                TEXT,
    environment           TEXT,
    reason                TEXT,
    logo                  TEXT,
    not_rated             INTEGER,
    adult_content         INTEGER,
    CHECK ((scale_minimum IS NULL) = (scale_maximum IS NULL)),
    CHECK (kind = 'score' OR scale_minimum IS NULL)
) STRICT;
