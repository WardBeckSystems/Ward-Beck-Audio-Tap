-- Languages (EBUCore language), each on a track, on a bus, or on the whole recording. The purpose is in entry_term (field
-- 'purpose').
CREATE TABLE language (
    entry_id INTEGER PRIMARY KEY REFERENCES entry(entry_id) ON DELETE CASCADE,
    language TEXT NOT NULL,
    place    TEXT NOT NULL CHECK (place IN ('track', 'bus', 'recording')),
    -- The name or the number of the track or the bus.
    name     TEXT CHECK ((name IS NULL) = (place = 'recording')),
    note     TEXT
) STRICT;
