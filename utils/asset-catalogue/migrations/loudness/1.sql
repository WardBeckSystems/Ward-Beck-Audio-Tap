-- The loudness of the whole file (EBUCore loudnessMetadata).
CREATE TABLE loudness (
    entry_id       INTEGER PRIMARY KEY REFERENCES entry(entry_id) ON DELETE CASCADE,
    -- A JSON (JavaScript Object Notation) list of the standards that the measurement follows.
    standards      TEXT NOT NULL,
    -- The recommendation that the file passed. NULL: it was not judged, or did not pass.
    recommendation TEXT,
    -- The tool that measured. NULL: not declared.
    tool_name      TEXT,
    tool_version   TEXT,
    tool_engine    INTEGER
) STRICT;

CREATE TABLE loudness_reading (
    entry_id INTEGER NOT NULL REFERENCES entry(entry_id) ON DELETE CASCADE,
    measure  TEXT NOT NULL,
    state    TEXT NOT NULL CHECK (state IN ('measured', 'minus_infinity', 'not_measured')),
    -- Only when it was measured. A value that was not measured is never a zero.
    value    REAL,
    -- Why it was not measured.
    reason   TEXT,
    PRIMARY KEY (entry_id, measure),
    CHECK ((state = 'measured') = (value IS NOT NULL) AND (state = 'not_measured') = (reason IS NOT NULL))
) STRICT, WITHOUT ROWID;
CREATE INDEX loudness_reading_by_value ON loudness_reading(measure, value);
