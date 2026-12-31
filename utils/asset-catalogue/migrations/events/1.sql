-- Events and actions (EBUCore event and action). The names are in entry_text (field 'name'), the descriptions too (field
-- 'description'), and the type is in entry_term (field 'type').
-- The person or the organisation is in the table party of the people (field 'agent').
CREATE TABLE event (
    entry_id                    INTEGER PRIMARY KEY REFERENCES entry(entry_id) ON DELETE CASCADE,
    kind                        TEXT NOT NULL CHECK (kind IN ('event', 'action')),
    identifier                  TEXT,
    start_date                  TEXT,
    end_date                    TEXT,
    note                        TEXT,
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
