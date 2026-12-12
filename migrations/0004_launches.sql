CREATE TABLE launches (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    owner_id text NOT NULL,
    build_id uuid NOT NULL REFERENCES builds ON DELETE CASCADE,
    origin_id uuid NOT NULL REFERENCES origins ON DELETE CASCADE,
    expires_at timestamptz NOT NULL DEFAULT now() + interval '8 hours'
);
CREATE INDEX launches_expiration ON launches(expires_at);

CREATE FUNCTION notify_resource() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
    row_data record;
    path text;
BEGIN
    IF TG_OP = 'DELETE' THEN row_data := OLD; ELSE row_data := NEW; END IF;
    IF TG_TABLE_NAME = 'documents' THEN
        path := row_data.kind || 's/' || row_data.id;
        IF row_data.kind = 'artifact' AND TG_OP = 'UPDATE' AND NEW.origin_id IS DISTINCT FROM OLD.origin_id THEN
            DELETE FROM launches l USING builds b WHERE b.id=l.build_id AND b.artifact_id=row_data.id;
        END IF;
    ELSIF TG_TABLE_NAME = 'build_logs' THEN
        path := 'builds/' || row_data.build_id || '/logs';
    ELSE
        path := TG_TABLE_NAME || '/' || row_data.id;
        IF TG_TABLE_NAME = 'builds' THEN
            PERFORM pg_notify('artifact_resources','artifacts/' || row_data.artifact_id || '/builds');
        END IF;
        IF TG_TABLE_NAME = 'origins' AND TG_OP = 'UPDATE' THEN
            DELETE FROM launches WHERE origin_id=row_data.id;
        END IF;
    END IF;
    PERFORM pg_notify('artifact_resources',path);
    RETURN NULL;
END $$;
CREATE TRIGGER document_changes AFTER INSERT OR UPDATE OR DELETE ON documents FOR EACH ROW EXECUTE FUNCTION notify_resource();
CREATE TRIGGER origin_changes AFTER INSERT OR UPDATE OR DELETE ON origins FOR EACH ROW EXECUTE FUNCTION notify_resource();
CREATE TRIGGER build_changes AFTER INSERT OR UPDATE OR DELETE ON builds FOR EACH ROW EXECUTE FUNCTION notify_resource();
CREATE TRIGGER log_changes AFTER INSERT ON build_logs FOR EACH ROW EXECUTE FUNCTION notify_resource();
