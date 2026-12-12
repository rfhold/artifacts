CREATE TABLE installations (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    owner_id text NOT NULL,
    artifact_id uuid NOT NULL,
    origin text NOT NULL,
    secret bytea UNIQUE NOT NULL,
    paired boolean NOT NULL DEFAULT false,
    expires_at timestamptz NOT NULL DEFAULT now()+interval '2 minutes',
    created_at timestamptz NOT NULL DEFAULT now()
);
ALTER TABLE launches ADD COLUMN installation_id uuid REFERENCES installations ON DELETE CASCADE;
CREATE UNIQUE INDEX installation_launch ON launches(installation_id,build_id);
CREATE TABLE notification_rules (
    installation_id uuid REFERENCES installations ON DELETE CASCADE,
    id text NOT NULL,
    server text NOT NULL,
    connection_id text NOT NULL,
    definition jsonb NOT NULL,
    cursor text,
    updated_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY(installation_id,id)
);

CREATE FUNCTION withdraw_installations() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_TABLE_NAME='documents' THEN
        IF OLD.kind='artifact' AND (TG_OP='DELETE' OR OLD.origin_id IS DISTINCT FROM NEW.origin_id) THEN
            DELETE FROM installations WHERE artifact_id=OLD.id;
        ELSIF OLD.kind='connection' AND (TG_OP='DELETE' OR OLD.body->>'endpoint' IS DISTINCT FROM NEW.body->>'endpoint') THEN
            DELETE FROM notification_rules WHERE connection_id=OLD.id::text;
        END IF;
    ELSIF TG_TABLE_NAME='origins' THEN
        DELETE FROM installations WHERE artifact_id IN (SELECT id FROM documents WHERE origin_id=OLD.id);
    ELSE
        DELETE FROM launches WHERE installation_id IN (SELECT id FROM installations WHERE artifact_id=OLD.artifact_id);
    END IF;
    RETURN NULL;
END $$;
CREATE TRIGGER reset_installations AFTER UPDATE OR DELETE ON documents FOR EACH ROW EXECUTE FUNCTION withdraw_installations();
CREATE TRIGGER reset_host AFTER UPDATE OF origin ON origins FOR EACH ROW WHEN (OLD.origin IS DISTINCT FROM NEW.origin) EXECUTE FUNCTION withdraw_installations();
CREATE TRIGGER reset_sessions AFTER UPDATE OF active ON promotions FOR EACH ROW WHEN (OLD.active IS DISTINCT FROM NEW.active) EXECUTE FUNCTION withdraw_installations();
