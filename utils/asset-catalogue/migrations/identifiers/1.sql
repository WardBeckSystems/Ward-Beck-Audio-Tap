-- Identifiers (EBUCore identifier) beside the UUID of the asset, which is not stored here: the key of the asset is that
-- UUID. The scheme and the format are in entry_term (fields 'scheme' and 'format').
CREATE TABLE identifier (
    entry_id                INTEGER PRIMARY KEY REFERENCES entry(entry_id) ON DELETE CASCADE,
    value                   TEXT NOT NULL,
    attributor_organisation TEXT,
    attributor_link         TEXT,
    note                    TEXT
) STRICT;
CREATE INDEX identifier_by_value ON identifier(value);
