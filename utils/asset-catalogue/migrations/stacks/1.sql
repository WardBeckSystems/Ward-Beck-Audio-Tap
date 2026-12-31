-- Version stacks: what the relations of the stack do not say. The stack is an asset with no file; its members, with their
-- order, role and note, are its relations hasVersion.
CREATE TABLE stack (
    asset_uuid   TEXT PRIMARY KEY NOT NULL REFERENCES asset(uuid) ON DELETE CASCADE,
    -- The member that is the current one. NULL: nobody chose one.
    current_uuid TEXT,
    note         TEXT
) STRICT, WITHOUT ROWID;

-- Where a person put the first sample of a member on the common line of the stack, in samples.
CREATE TABLE stack_place (
    stack_uuid  TEXT NOT NULL REFERENCES stack(asset_uuid) ON DELETE CASCADE,
    member_uuid TEXT NOT NULL,
    sample      INTEGER NOT NULL,
    PRIMARY KEY (stack_uuid, member_uuid)
) STRICT, WITHOUT ROWID;
