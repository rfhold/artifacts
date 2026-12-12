ALTER TABLE documents ADD COLUMN principal text NOT NULL DEFAULT 'default',
    ADD COLUMN acl jsonb NOT NULL DEFAULT '{}',
    ADD COLUMN acl_revision integer NOT NULL DEFAULT 1;
ALTER TABLE origins ADD COLUMN principal text NOT NULL DEFAULT 'default';
ALTER TABLE launches ADD COLUMN actor text;
ALTER TABLE installations ADD COLUMN actor text;

CREATE TABLE blob_uploads (
    principal text NOT NULL,
    hash text NOT NULL,
    PRIMARY KEY (principal, hash)
);

CREATE FUNCTION can_access(owner_id text, policy jsonb, subject text, capability text)
RETURNS boolean LANGUAGE sql IMMUTABLE AS $$
    SELECT coalesce(CASE
        WHEN subject IS NULL OR subject='' THEN false
        WHEN subject='public' THEN capability='view' AND policy->'public'='true'::jsonb
        WHEN subject=owner_id THEN true
        ELSE EXISTS (
            SELECT FROM (VALUES (policy->'members'->>subject), (policy->>'authenticated')) AS r(role_name)
            WHERE CASE capability
                WHEN 'view' THEN role_name IN ('viewer','editor','admin')
                WHEN 'edit' THEN role_name IN ('editor','admin')
                WHEN 'admin' THEN role_name='admin'
                WHEN 'import' THEN role_name IN ('editor','admin','importer')
                ELSE false END
        )
    END,false)
$$;
