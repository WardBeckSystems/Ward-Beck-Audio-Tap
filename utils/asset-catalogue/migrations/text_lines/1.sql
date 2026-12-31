-- Timed text (EBUCore textLine): captions, notes and review notes. The type is in entry_term (field 'type').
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
    timecode_drop_frame         INTEGER,
    -- The person or the organisation (src/agent.rs). NULL kind: there is none.
    agent_kind                  TEXT CHECK (agent_kind IN ('person', 'organisation')),
    agent_name                  TEXT,
    agent_link                  TEXT,
    agent_declared_public       INTEGER
) STRICT;
