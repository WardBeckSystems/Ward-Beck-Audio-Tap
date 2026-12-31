-- Dates (EBUCore date). The date and the time are in entry_dates (field 'dates'), and the type of an alternative date in
-- entry_term. The kinds are the names of the EBUCore elements.
CREATE TABLE asset_date (
    entry_id      INTEGER PRIMARY KEY REFERENCES entry(entry_id) ON DELETE CASCADE,
    kind          TEXT NOT NULL,
    -- The day of the schedule, 2026-12-30. NULL: nobody declared one, and the day is that of the date.
    broadcast_day TEXT CHECK (length(broadcast_day) = 10),
    precision     TEXT,
    note          TEXT
) STRICT;
CREATE INDEX asset_date_by_broadcast_day ON asset_date(broadcast_day);
