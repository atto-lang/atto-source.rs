-- Provision once, as an administrator, in the trusted supervisor's database.
-- Only the current recoverable snapshot is retained. Never truncate or reuse
-- an actor id while a previous supervisor could still be active.
BEGIN;
CREATE SCHEMA atto_checkpoint;
CREATE TABLE atto_checkpoint.head (
    actor numeric(20,0) PRIMARY KEY CHECK (actor BETWEEN 1 AND 18446744073709551615),
    incarnation numeric(20,0) NOT NULL CHECK (incarnation BETWEEN 1 AND 18446744073709551615),
    version numeric(20,0) NOT NULL DEFAULT 0 CHECK (version BETWEEN 0 AND 18446744073709551615),
    writer numeric(20,0),
    body bytea,
    CHECK ((version = 0 AND writer IS NULL AND body IS NULL)
        OR (version > 0 AND writer IS NOT NULL AND writer BETWEEN 1 AND incarnation
            AND body IS NOT NULL AND octet_length(body) BETWEEN 1 AND 65536))
);
COMMIT;
