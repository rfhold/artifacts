CREATE TABLE connection_oauth (
    owner_id text NOT NULL,
    connection_id uuid NOT NULL,
    kind text GENERATED ALWAYS AS ('connection') STORED,
    secrets bytea NOT NULL,
    flow_id uuid UNIQUE,
    state_hash bytea UNIQUE,
    expires_at timestamptz,
    status text CHECK (status IN ('pending','authorized','failed','expired')),
    PRIMARY KEY (owner_id,connection_id),
    FOREIGN KEY (owner_id,kind,connection_id) REFERENCES documents(owner_id,kind,id) ON DELETE CASCADE
);

CREATE FUNCTION invalidate_connection_oauth() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    DELETE FROM connection_oauth WHERE owner_id=OLD.owner_id AND connection_id=OLD.id;
    RETURN NEW;
END
$$;

CREATE TRIGGER reset_oauth AFTER UPDATE OF body ON documents
FOR EACH ROW WHEN (OLD.kind='connection' AND
    (OLD.body->'endpoint', OLD.body->'auth', OLD.body->'requestedScopes') IS DISTINCT FROM
    (NEW.body->'endpoint', NEW.body->'auth', NEW.body->'requestedScopes'))
EXECUTE FUNCTION invalidate_connection_oauth();
