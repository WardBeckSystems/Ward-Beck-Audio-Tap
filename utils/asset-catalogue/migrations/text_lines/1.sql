-- Timed text (EBUCore textLine): captions, notes and review notes. The type is in entry_term (field 'type').
-- The person or the organisation is in the table party of the people (field 'agent').
CREATE TABLE text_line (
    entry_id                    INTEGER PRIMARY KEY REFERENCES entry(entry_id) ON DELETE CASCADE,
    language                    TEXT,
    content                     TEXT NOT NULL,
    link                        TEXT,
    identifier                  TEXT,
    reading_order               TEXT,
    -- The position (src/timeline.rs). NULL sample: there is none.
    sample                      INTEGER,
    sample_rate                 INTEGER,
    duration_samples            INTEGER,
    timecode                    TEXT,
    timecode_edit_rate          INTEGER,
    timecode_factor_numerator   INTEGER,
    timecode_factor_denominator INTEGER,
    timecode_drop_frame         INTEGER
) STRICT;
