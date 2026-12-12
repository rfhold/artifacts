CREATE TABLE documents (
    owner_id text NOT NULL,
    kind text NOT NULL CHECK (kind IN ('artifact', 'store', 'connection')),
    id uuid NOT NULL,
    revision integer NOT NULL DEFAULT 1,
    body jsonb NOT NULL CHECK (jsonb_typeof(body) = 'object'),
    updated_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (owner_id, kind, id)
);

CREATE UNIQUE INDEX store_name ON documents (owner_id, (body->>'name')) WHERE kind = 'store';
