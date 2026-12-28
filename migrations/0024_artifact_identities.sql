-- An endpoint audience names an artifact UUID across promotions and owners.
-- Keep the unique reservation even after the document is deleted.
CREATE TABLE artifact_identities (
    id uuid PRIMARY KEY,
    deleted_at timestamptz
);
LOCK TABLE documents IN SHARE ROW EXCLUSIVE MODE;
INSERT INTO artifact_identities(id) SELECT id FROM documents WHERE kind='artifact';

CREATE FUNCTION reserve_artifact_identity() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP='INSERT' THEN
        INSERT INTO artifact_identities(id) VALUES (NEW.id);
        RETURN NEW;
    END IF;
    IF TG_OP='UPDATE' THEN
        RAISE EXCEPTION 'Artifact identity is immutable';
    END IF;
    UPDATE artifact_identities SET deleted_at=now() WHERE id=OLD.id;
    DELETE FROM mcp_grants WHERE right(resource,41)='/mcp/' || OLD.id::text;
    RETURN OLD;
END $$;
CREATE TRIGGER reserve_artifact AFTER INSERT ON documents
    FOR EACH ROW WHEN (NEW.kind='artifact') EXECUTE FUNCTION reserve_artifact_identity();
CREATE TRIGGER immutable_artifact BEFORE UPDATE OF id,kind ON documents
    FOR EACH ROW WHEN ((OLD.kind='artifact' OR NEW.kind='artifact')
        AND (OLD.id<>NEW.id OR OLD.kind<>NEW.kind)) EXECUTE FUNCTION reserve_artifact_identity();
CREATE TRIGGER retire_artifact AFTER DELETE ON documents
    FOR EACH ROW WHEN (OLD.kind='artifact') EXECUTE FUNCTION reserve_artifact_identity();
