-- The EBUCore sidecars of archived recordings (WardBeckSystems/WBSps.ca-Site-building-tools#163).

-- The folders in which a person asked for sidecars, and what may go into them. Empty, as delivered: no sidecar is written.
CREATE TABLE sidecar_folder (
    folder  TEXT PRIMARY KEY NOT NULL,
    profile TEXT NOT NULL REFERENCES export_profile(name)
) STRICT, WITHOUT ROWID;

-- The queue: one row for each recording that has a sidecar or gets one, with its newest state.
CREATE TABLE sidecar (
    -- The path of the recording, not that of the sidecar.
    path            TEXT PRIMARY KEY NOT NULL REFERENCES asset_file(path) ON DELETE CASCADE,
    state           TEXT NOT NULL CHECK (state IN ('queued', 'done', 'refused', 'failed')),
    attempts        INTEGER NOT NULL DEFAULT 0,
    -- The checksum of the document that a worker writes now. A worker that finds another one here was overtaken.
    document_sha256 TEXT,
    -- In seconds since 1970: not before this time.
    due             INTEGER NOT NULL,
    message         TEXT,
    changed_at      TEXT NOT NULL
) STRICT, WITHOUT ROWID;

-- The checksum of every sidecar that this catalogue wrote, or that a person let it replace. Only such a file is ever replaced.
CREATE TABLE sidecar_written (
    asset_uuid TEXT NOT NULL REFERENCES asset(uuid) ON DELETE CASCADE,
    sha256     TEXT NOT NULL,
    PRIMARY KEY (asset_uuid, sha256)
) STRICT, WITHOUT ROWID;
