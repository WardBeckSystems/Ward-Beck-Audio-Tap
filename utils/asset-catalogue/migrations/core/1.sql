-- The tables that every data type shares. A file here never changes once it is released: the next change is 2.sql.

CREATE TABLE asset (
    uuid          TEXT PRIMARY KEY NOT NULL CHECK (length(uuid) = 36),
    -- An archived asset is never written to. An asset becomes an export only when its file says that it is one.
    role          TEXT NOT NULL CHECK (role IN ('archived', 'export')),
    -- The checksum of the audio, as the file declares it. NULL: not declared.
    audio_sha256  TEXT,
    -- The asset that this one was made from. It is not a foreign key: the source may not be in this catalogue.
    source_uuid   TEXT,
    -- When a person archived an export. From then on it stays archived. NULL: nobody did.
    archived_at   TEXT,
    -- One more at each edit, so that an editor can see that somebody else was first.
    revision      INTEGER NOT NULL DEFAULT 0,
    registered_at TEXT NOT NULL,
    changed_at    TEXT NOT NULL
) STRICT, WITHOUT ROWID;

-- What may go into a file, by name: a JSON list of data types.
CREATE TABLE export_profile (
    name       TEXT PRIMARY KEY NOT NULL,
    data_types TEXT NOT NULL
) STRICT, WITHOUT ROWID;

-- Where a file of the asset was last seen. A path is only a place, never an identity.
CREATE TABLE asset_file (
    path       TEXT PRIMARY KEY NOT NULL,
    asset_uuid TEXT NOT NULL REFERENCES asset(uuid) ON DELETE CASCADE,
    seen_at    TEXT NOT NULL,
    -- NULL: nothing is ever written to this file.
    profile    TEXT REFERENCES export_profile(name)
) STRICT, WITHOUT ROWID;
CREATE INDEX asset_file_by_asset ON asset_file(asset_uuid);

-- Where a value comes from. NULL: not declared.
CREATE TABLE value_source (
    source_id INTEGER PRIMARY KEY,
    kind      TEXT NOT NULL,
    name      TEXT,
    reference TEXT
) STRICT;

-- One value of one data type. Its own columns are in the table of the type, under the same entry_id.
CREATE TABLE entry (
    entry_id   INTEGER PRIMARY KEY AUTOINCREMENT,
    asset_uuid TEXT NOT NULL REFERENCES asset(uuid) ON DELETE CASCADE,
    data_type  TEXT NOT NULL,
    position   INTEGER NOT NULL,
    source_id  INTEGER NOT NULL REFERENCES value_source(source_id),
    changed_at TEXT NOT NULL
) STRICT;
CREATE INDEX entry_by_asset ON entry(asset_uuid, data_type, position);

-- Text with its language, for any field of any data type.
CREATE TABLE entry_text (
    entry_id INTEGER NOT NULL REFERENCES entry(entry_id) ON DELETE CASCADE,
    field    TEXT NOT NULL,
    position INTEGER NOT NULL,
    language TEXT,
    content  TEXT NOT NULL,
    PRIMARY KEY (entry_id, field, position)
) STRICT, WITHOUT ROWID;

-- A term of a controlled vocabulary, for any field: the attribute groups typeGroup, statusGroup and formatGroup of EBUCore.
CREATE TABLE entry_term (
    entry_id   INTEGER NOT NULL REFERENCES entry(entry_id) ON DELETE CASCADE,
    field      TEXT NOT NULL,
    label      TEXT,
    definition TEXT,
    link       TEXT,
    source     TEXT,
    namespace  TEXT,
    language   TEXT,
    thesaurus  TEXT,
    PRIMARY KEY (entry_id, field)
) STRICT, WITHOUT ROWID;

-- The attribute group dateGroup of EBUCore, for any field.
CREATE TABLE entry_dates (
    entry_id   INTEGER NOT NULL REFERENCES entry(entry_id) ON DELETE CASCADE,
    field      TEXT NOT NULL,
    year       TEXT,
    date       TEXT,
    time       TEXT,
    start_year TEXT,
    start_date TEXT,
    start_time TEXT,
    end_year   TEXT,
    end_date   TEXT,
    end_time   TEXT,
    period     TEXT,
    PRIMARY KEY (entry_id, field)
) STRICT, WITHOUT ROWID;

-- Full-text search. The triggers keep the index in step inside the transaction of the edit.
CREATE TABLE search_line (
    line_id  INTEGER PRIMARY KEY,
    entry_id INTEGER NOT NULL REFERENCES entry(entry_id) ON DELETE CASCADE,
    language TEXT,
    content  TEXT NOT NULL
) STRICT;
CREATE INDEX search_line_by_entry ON search_line(entry_id);
CREATE VIRTUAL TABLE search_index USING fts5(content, content = 'search_line', content_rowid = 'line_id', tokenize = 'unicode61 remove_diacritics 2');
CREATE TRIGGER search_line_added AFTER INSERT ON search_line BEGIN
    INSERT INTO search_index(rowid, content) VALUES (new.line_id, new.content);
END;
CREATE TRIGGER search_line_removed AFTER DELETE ON search_line BEGIN
    INSERT INTO search_index(search_index, rowid, content) VALUES ('delete', old.line_id, old.content);
END;

-- The write-back queue: one row for each file, with its newest state.
CREATE TABLE write_back (
    path       TEXT PRIMARY KEY NOT NULL REFERENCES asset_file(path) ON DELETE CASCADE,
    state      TEXT NOT NULL CHECK (state IN ('queued', 'running', 'done', 'refused', 'failed')),
    -- The revision of the asset that is to be written, or was.
    revision   INTEGER NOT NULL,
    attempts   INTEGER NOT NULL DEFAULT 0,
    -- Made new each time that a worker takes the row, so that a worker that was overtaken can see it.
    claim      TEXT,
    -- In seconds since 1970: not before this time, or (running) since when.
    due        INTEGER NOT NULL,
    message    TEXT,
    changed_at TEXT NOT NULL
) STRICT, WITHOUT ROWID;
