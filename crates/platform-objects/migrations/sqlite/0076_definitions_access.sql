-- What a replica's definitions were last taken under (ADR 0024, "Access
-- that changes without a definition"): the access version the server sent
-- for the member, and the one of the replica's own caller. Both are empty
-- until the next definitions are taken, which a device holding neither
-- does at its next sync.
ALTER TABLE replica_sync ADD COLUMN definitions_server_access TEXT;
ALTER TABLE replica_sync ADD COLUMN definitions_caller_access TEXT;
