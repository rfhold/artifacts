-- Only the explicitly mapped legacy identity can use pre-migration grants.
ALTER TABLE connection_oauth
    ADD COLUMN actor text NOT NULL DEFAULT 'default' CHECK (actor NOT IN ('', 'public')),
    ADD COLUMN grant_id uuid NOT NULL DEFAULT gen_random_uuid(),
    DROP CONSTRAINT connection_oauth_pkey;
ALTER TABLE connection_oauth
    ALTER COLUMN actor DROP DEFAULT,
    ADD PRIMARY KEY (owner_id,connection_id,actor);

CREATE OR REPLACE FUNCTION revoke_remote_rules() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF OLD.status='authorized' AND (TG_OP='DELETE' OR NEW.status IS DISTINCT FROM 'authorized') THEN
        UPDATE notification_rules r SET cursor=NULL, updated_at=clock_timestamp()
        FROM installations i
        WHERE r.connection_id=OLD.connection_id::text AND r.installation_id=i.id
          AND i.owner_id=OLD.owner_id AND i.actor=OLD.actor;
    END IF;
    RETURN NULL;
END $$;

-- Endpoint, authentication and scope changes invalidate every user's grant
-- through reset_oauth. Sharing changes invalidate only users losing access.
CREATE FUNCTION invalidate_unshared_oauth() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    DELETE FROM connection_oauth
    WHERE owner_id=OLD.owner_id AND connection_id=OLD.id
      AND can_access(OLD.principal,OLD.acl,actor,'view')
      AND can_access(NEW.principal,NEW.acl,actor,'view') IS NOT TRUE;
    RETURN NEW;
END $$;
CREATE TRIGGER reset_unshared_oauth AFTER UPDATE OF principal,acl ON documents
    FOR EACH ROW WHEN (OLD.kind='connection')
    EXECUTE FUNCTION invalidate_unshared_oauth();
