-- Keep the head after expiry so an empty replay can still report a gap.
CREATE TABLE endpoint_event_streams (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    build_id uuid NOT NULL REFERENCES builds ON DELETE CASCADE,
    actor text NOT NULL CHECK (actor NOT IN ('', 'public')),
    name text NOT NULL CHECK (name <> ''),
    head bigint NOT NULL CHECK (head > 0),
    UNIQUE (build_id, actor, name)
);

CREATE TABLE endpoint_events (
    stream_id bigint NOT NULL REFERENCES endpoint_event_streams ON DELETE CASCADE,
    seq bigint NOT NULL CHECK (seq > 0),
    id uuid NOT NULL DEFAULT gen_random_uuid(),
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    data json NOT NULL CHECK (octet_length(data::text) <= 65536),
    PRIMARY KEY (stream_id, seq)
);
CREATE INDEX endpoint_events_expiry ON endpoint_events (created_at);
