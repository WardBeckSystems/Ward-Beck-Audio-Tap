-- The technical format (EBUCore format with audioFormat and containerFormat). The types are in entry_term (fields 'type',
-- 'container_encoding', 'audio_encoding', 'track_configuration' and 'locator 0', 'locator 1' …).
CREATE TABLE technical_format (
    entry_id         INTEGER PRIMARY KEY REFERENCES entry(entry_id) ON DELETE CASCADE,
    -- The formatId, which a publication refers to.
    format_id        TEXT,
    name             TEXT,
    file_size        INTEGER,
    mime_type        TEXT,
    start_units      INTEGER,
    start_rate       INTEGER,
    duration_units   INTEGER,
    duration_rate    INTEGER,
    -- 1: there is a container, also when nothing more is known of it.
    has_container    INTEGER NOT NULL,
    container_name   TEXT,
    has_audio        INTEGER NOT NULL,
    audio_name       TEXT,
    sampling_rate    INTEGER,
    sample_size      INTEGER,
    sample_type      TEXT,
    bit_rate         INTEGER,
    bit_rate_mode    TEXT,
    channels         INTEGER
) STRICT;
CREATE INDEX technical_format_by_identifier ON technical_format(format_id);

-- The typed technical attributes (Tech 3293 section 3.6) of the container and of the audio.
CREATE TABLE technical_format_attribute (
    entry_id INTEGER NOT NULL REFERENCES entry(entry_id) ON DELETE CASCADE,
    part     TEXT NOT NULL CHECK (part IN ('container', 'audio')),
    position INTEGER NOT NULL,
    name     TEXT NOT NULL,
    -- As JSON (JavaScript Object Notation): the type of the value stays with it.
    value    TEXT NOT NULL,
    unit     TEXT,
    PRIMARY KEY (entry_id, part, position)
) STRICT, WITHOUT ROWID;

CREATE TABLE technical_format_locator (
    entry_id INTEGER NOT NULL REFERENCES entry(entry_id) ON DELETE CASCADE,
    position INTEGER NOT NULL,
    address  TEXT NOT NULL,
    PRIMARY KEY (entry_id, position)
) STRICT, WITHOUT ROWID;
