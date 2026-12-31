-- Subjects, topics and themes (EBUCore subject, topic and theme). A tag is a subject with the type "tag". The keywords and
-- the definitions are in entry_text (fields 'subject' and 'definition'), the type in entry_term, and who wrote it in party
-- (field 'attributor').
CREATE TABLE subject (
    entry_id INTEGER PRIMARY KEY REFERENCES entry(entry_id) ON DELETE CASCADE,
    kind     TEXT NOT NULL CHECK (kind IN ('subject', 'topic', 'theme')),
    link     TEXT,
    note     TEXT
) STRICT;
