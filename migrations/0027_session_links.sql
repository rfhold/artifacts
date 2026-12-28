CREATE TABLE session_links (
    actor text NOT NULL,
    artifact_id uuid NOT NULL,
    session text NOT NULL,
    label text,
    linked_at timestamptz NOT NULL DEFAULT now(),
    heard_at timestamptz,
    PRIMARY KEY (actor, artifact_id)
);
CREATE INDEX session_links_session ON session_links(actor, session);

CREATE TABLE session_messages (
    seq bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    id uuid UNIQUE NOT NULL DEFAULT gen_random_uuid(),
    actor text NOT NULL,
    artifact_id uuid NOT NULL,
    session text,
    handed_over boolean NOT NULL DEFAULT false,
    text text NOT NULL,
    about text,
    route text NOT NULL,
    version integer NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    reply text,
    answered_at timestamptz
);
CREATE INDEX session_messages_artifact ON session_messages(actor, artifact_id, seq);
CREATE INDEX session_messages_session ON session_messages(actor, session, seq);

CREATE TABLE open_pages (
    id uuid PRIMARY KEY,
    installation_id uuid NOT NULL REFERENCES installations ON DELETE CASCADE,
    actor text NOT NULL,
    artifact_id uuid NOT NULL,
    route text NOT NULL,
    title text NOT NULL,
    goto text,
    moves integer NOT NULL DEFAULT 0,
    seen_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX open_pages_artifact ON open_pages(actor, artifact_id);

CREATE FUNCTION forget_session_links() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    DELETE FROM session_links WHERE artifact_id=OLD.id;
    UPDATE session_messages SET answered_at=now() WHERE artifact_id=OLD.id AND answered_at IS NULL;
    RETURN NULL;
END $$;
CREATE TRIGGER forget_session_links AFTER DELETE ON documents
    FOR EACH ROW WHEN (OLD.kind='artifact') EXECUTE FUNCTION forget_session_links();
