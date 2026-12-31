-- Relations (EBUCore relation, isDerivedFrom, isVersionOf and the others). Each edge is kept once, with the asset that
-- declares it; the other asset finds it by target_uuid. The type is in entry_term (field 'type'), and so is the scheme of
-- an identifier (field 'scheme').
CREATE TABLE relation (
    entry_id             INTEGER PRIMARY KEY REFERENCES entry(entry_id) ON DELETE CASCADE,
    -- The name of the EBUCore element.
    name                 TEXT NOT NULL,
    -- The other asset. It is not a foreign key: it may not be in this catalogue.
    target_uuid          TEXT CHECK (length(target_uuid) = 36),
    target_identifier    TEXT,
    target_link          TEXT,
    target_text          TEXT,
    running_order_number INTEGER,
    group_size           INTEGER,
    ordered_group        INTEGER,
    note                 TEXT,
    CHECK ((target_uuid IS NOT NULL) + (target_identifier IS NOT NULL) + (target_link IS NOT NULL) + (target_text IS NOT NULL) = 1)
) STRICT;
CREATE INDEX relation_by_target ON relation(target_uuid);
