-- Who provides the documents of this catalogue (EBUCore metadataProvider). There is one or none.
CREATE TABLE metadata_provider (
    only_one INTEGER PRIMARY KEY CHECK (only_one = 1),
    -- The party, as the interface has it (JSON, JavaScript Object Notation). It belongs to no entry, so it cannot be in the
    -- table party.
    party    TEXT NOT NULL CHECK (json_valid(party))
) STRICT;
