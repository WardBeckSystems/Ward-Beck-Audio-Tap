-- The declaration of the Audio Definition Model of a recording (WardBeckSystems/WBSps.ca-Site-building-tools#179): its
-- beds and objects. It is read and written as a whole, so it is one text in JSON (JavaScript Object Notation).
CREATE TABLE audio_definition_model (
    entry_id    INTEGER PRIMARY KEY REFERENCES entry(entry_id) ON DELETE CASCADE,
    declaration TEXT NOT NULL
) STRICT;
