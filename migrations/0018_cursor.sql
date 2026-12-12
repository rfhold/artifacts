CREATE TABLE store_event_cursor_key (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    secret bytea NOT NULL CHECK (octet_length(secret) = 32)
);

-- Use core PostgreSQL CSPRNG-backed UUIDs without requiring pgcrypto.
INSERT INTO store_event_cursor_key (secret)
VALUES (sha256(uuid_send(gen_random_uuid()) || uuid_send(gen_random_uuid()) || uuid_send(gen_random_uuid())));
