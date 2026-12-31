-- What was published (EBUCore publicationHistory). The types of the service, the medium and the channel are in
-- entry_term (fields 'service', 'medium' and 'channel'), and the regions too ('region 0', 'region 1' …).
CREATE TABLE published_event (
    entry_id         INTEGER PRIMARY KEY REFERENCES entry(entry_id) ON DELETE CASCADE,
    event_id         TEXT NOT NULL,
    name             TEXT,
    date             TEXT NOT NULL,
    time             TEXT,
    duration         TEXT,
    -- The day of the schedule that the event belongs to: the day before `date` when it is after midnight.
    schedule_date    TEXT,
    service_name     TEXT,
    service_link     TEXT,
    medium_name      TEXT,
    medium_link      TEXT,
    channel_name     TEXT,
    channel_link     TEXT,
    first_showing    INTEGER,
    last_showing     INTEGER,
    live             INTEGER,
    live_production  INTEGER,
    free             INTEGER,
    note             TEXT,
    -- The formatId of the technical format (#178), and the rightsID of each of the rights (#185) with a space between two.
    -- They are no foreign keys: those values may come later, or be in another catalogue.
    format_id        TEXT,
    rights_ids       TEXT,
    related_events   TEXT
) STRICT;
CREATE INDEX published_event_by_identifier ON published_event(event_id);
CREATE INDEX published_event_by_date ON published_event(date);
