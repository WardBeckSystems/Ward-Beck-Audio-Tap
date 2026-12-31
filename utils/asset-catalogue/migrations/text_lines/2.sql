-- Review notes (#157): when a line was written, how far it is, and its answers. NULL state: the line is no review note.
ALTER TABLE text_line ADD COLUMN written_at TEXT;
ALTER TABLE text_line ADD COLUMN state TEXT CHECK (state IN ('open', 'answered', 'done'));
-- The revision that the asset got with the last change of this line. Two editors of one note see by it who was first.
ALTER TABLE text_line ADD COLUMN line_revision INTEGER NOT NULL DEFAULT 0;

-- The person who answered is in the table party of the people (field 'answer 0', 'answer 1' …).
CREATE TABLE text_line_answer (
    entry_id   INTEGER NOT NULL REFERENCES entry(entry_id) ON DELETE CASCADE,
    position   INTEGER NOT NULL,
    -- Made by the program of the writer, so that an answer that is sent twice is kept once.
    identifier TEXT NOT NULL,
    language   TEXT,
    content    TEXT NOT NULL,
    written_at TEXT,
    PRIMARY KEY (entry_id, position),
    UNIQUE (entry_id, identifier)
) STRICT, WITHOUT ROWID;
