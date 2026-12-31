-- Which fields of an asset come from the asset that it was made from. A field is one data type of one asset, or one kind of
-- it when the values have a kind: the main titles. A field with values and with no row here is local, and one with no
-- values and no row is open: a correction fills it.
CREATE TABLE inherited_field (
    asset_uuid  TEXT NOT NULL REFERENCES asset(uuid) ON DELETE CASCADE,
    data_type   TEXT NOT NULL,
    -- Empty: the data type has no kinds.
    kind        TEXT NOT NULL,
    -- 'local': no correction changes the field, also when it is empty.
    state       TEXT NOT NULL CHECK (state IN ('inherited', 'local')),
    -- The asset whose values these are. NULL: a person said that they are inherited, and no correction has come yet. It is not
    -- a foreign key, as with every relation.
    origin_uuid TEXT,
    PRIMARY KEY (asset_uuid, data_type, kind),
    CHECK (state = 'inherited' OR origin_uuid IS NULL)
) STRICT, WITHOUT ROWID;

-- Which entry of the origin an inherited entry is a copy of, so that the note of this file stays with its value.
CREATE TABLE inherited_entry (
    entry_id     INTEGER PRIMARY KEY REFERENCES entry(entry_id) ON DELETE CASCADE,
    -- Not a foreign key: the entry of the origin can be gone, and its number is never used again.
    origin_entry INTEGER NOT NULL
) STRICT;
