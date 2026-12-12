ALTER TABLE launches ADD COLUMN browser_session bytea REFERENCES browser_sessions ON DELETE CASCADE;

CREATE FUNCTION clear_artifact_access() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    DELETE FROM artifact_consents WHERE artifact_id=OLD.id;
    RETURN OLD;
END $$;
CREATE TRIGGER clear_artifact_access AFTER DELETE ON documents
    FOR EACH ROW WHEN (OLD.kind='artifact') EXECUTE FUNCTION clear_artifact_access();
