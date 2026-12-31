-- Parts (EBUCore part): the ranges and the markers of the timeline. The titles are in entry_text (field 'title') and the
-- type is in entry_term (field 'type').
CREATE TABLE part (
    entry_id                    INTEGER PRIMARY KEY REFERENCES entry(entry_id) ON DELETE CASCADE,
    identifier                  TEXT,
    name                        TEXT,
    definition                  TEXT,
    number                      INTEGER,
    total_number                INTEGER,
    -- The virtual clip that this part is (#160). It is not a foreign key: this catalogue does not have the clips.
    clip_uuid                   TEXT CHECK (length(clip_uuid) = 36),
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
