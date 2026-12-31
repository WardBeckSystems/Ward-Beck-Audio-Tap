-- Coverage (EBUCore coverage). The text is in entry_text (field 'coverage') and the type in entry_term. The names, the
-- types and the dates of a place or a period are in the shared tables, under a field with its position: 'place 0 name'.
CREATE TABLE coverage_place (
    entry_id  INTEGER NOT NULL REFERENCES entry(entry_id) ON DELETE CASCADE,
    position  INTEGER NOT NULL,
    link      TEXT,
    code      TEXT,
    -- In degrees, north and east positive. Both or neither.
    latitude  REAL,
    longitude REAL,
    note      TEXT,
    PRIMARY KEY (entry_id, position),
    CHECK ((latitude IS NULL) = (longitude IS NULL))
) STRICT, WITHOUT ROWID;

CREATE TABLE coverage_period (
    entry_id INTEGER NOT NULL REFERENCES entry(entry_id) ON DELETE CASCADE,
    position INTEGER NOT NULL,
    link     TEXT,
    PRIMARY KEY (entry_id, position)
) STRICT, WITHOUT ROWID;
