ALTER TABLE notification_rules
    ADD COLUMN purpose text,
    ADD COLUMN paused text CHECK (paused IN ('review','reconnect','removed','revoked')),
    ADD COLUMN target jsonb;

-- A device may receive an access notice even when no app rule is authorized.
ALTER TABLE notification_deliveries
    ALTER COLUMN rule_id DROP NOT NULL,
    ADD FOREIGN KEY (installation_id) REFERENCES installations ON DELETE CASCADE,
    ADD COLUMN enrollment uuid,
    ADD COLUMN actor text,
    ADD COLUMN event_seq bigint;
CREATE UNIQUE INDEX notification_notice ON notification_deliveries(installation_id,dedup)
    WHERE rule_id IS NULL;

-- Retain preferences, but never resume a stream across credential changes.
CREATE OR REPLACE FUNCTION revoke_remote_rules() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF OLD.status='authorized' AND (TG_OP='DELETE' OR NEW.status IS DISTINCT FROM 'authorized'
        OR OLD.grant_id IS DISTINCT FROM NEW.grant_id) THEN
        UPDATE notification_rules r SET cursor=NULL,updated_at=clock_timestamp()
        FROM installations i WHERE i.id=r.installation_id AND i.owner_id=OLD.owner_id
            AND i.actor=OLD.actor AND r.connection_id=OLD.connection_id::text;
    END IF;
    RETURN NULL;
END $$;
DROP TRIGGER revoke_remote_notifications ON connection_oauth;
CREATE TRIGGER revoke_remote_notifications AFTER DELETE OR UPDATE OF status,grant_id ON connection_oauth
    FOR EACH ROW EXECUTE FUNCTION revoke_remote_rules();

CREATE OR REPLACE FUNCTION withdraw_installations() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_TABLE_NAME='documents' THEN
        IF OLD.kind='artifact' AND (TG_OP='DELETE' OR OLD.origin_id IS DISTINCT FROM NEW.origin_id) THEN
            DELETE FROM installations WHERE artifact_id=OLD.id;
        ELSIF OLD.kind='connection' AND (TG_OP='DELETE' OR
              (OLD.body->'endpoint', OLD.body->'auth', OLD.body->'requestedScopes') IS DISTINCT FROM
              (NEW.body->'endpoint', NEW.body->'auth', NEW.body->'requestedScopes')) THEN
            UPDATE notification_rules SET cursor=NULL,updated_at=clock_timestamp()
                WHERE connection_id=OLD.id::text;
        END IF;
    ELSIF TG_TABLE_NAME='origins' THEN
        DELETE FROM installations WHERE artifact_id IN (SELECT id FROM documents WHERE origin_id=OLD.id);
    ELSE
        DELETE FROM launches WHERE installation_id IN (SELECT id FROM installations WHERE artifact_id=OLD.artifact_id);
    END IF;
    RETURN NULL;
END $$;

CREATE FUNCTION clear_notification_enrollment() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    DELETE FROM push_subscriptions WHERE installation_id=OLD.id;
    DELETE FROM notification_rules WHERE installation_id=OLD.id;
    RETURN NEW;
END $$;
CREATE TRIGGER clear_notification_enrollment AFTER UPDATE OF actor,paired ON installations
    FOR EACH ROW WHEN (OLD.actor IS DISTINCT FROM NEW.actor OR NOT NEW.paired)
    EXECUTE FUNCTION clear_notification_enrollment();

CREATE VIEW notification_authority AS
SELECT i.id AS installation_id,i.owner_id,i.actor,i.artifact_id,
       d.body->'versions'->(b.version-1) AS version,
       r.id,r.connection_id,r.definition,r.purpose,r.target,r.updated_at::text AS generation,
       r.paused,
       can_access(d.principal,d.acl,i.actor,'view') AS visible,
       c.id IS NOT NULL AS present,
       can_access(c.principal,c.acl,i.actor,'view') AS shared,
       jsonb_build_array(c.body->'endpoint',c.body->'auth',c.body->'requestedScopes') AS destination,
       coalesce(c.body->>'auth'='none' OR (c.body->>'auth'='dcr' AND a.status='authorized'),false) AS connected,
       store.id IS NOT NULL AS store_present,
       CASE WHEN r.definition#>>'{event,name}'='schema.updated'
            THEN can_access(store.principal,store.acl,i.actor,'admin')
            ELSE store.principal=i.actor OR EXISTS (
                SELECT FROM jsonb_each(CASE WHEN jsonb_typeof(store.acl#>'{roles,grants}')='object'
                    THEN store.acl#>'{roles,grants}' END) roles,
                    LATERAL jsonb_array_elements(CASE WHEN jsonb_typeof(roles.value)='array' THEN roles.value END) g
                WHERE (store.acl->'assignments'->i.actor ? roles.key OR store.acl#>'{assignments,authenticated}' ? roles.key)
                  AND g->'operations' ? 'read'
                  AND ((r.definition#>>'{event,name}' LIKE 'record.%' AND g ? 'collection' AND
                       (r.definition#>>'{event,arguments,collection}' IS NULL OR
                         r.definition#>>'{event,arguments,collection}'=g->>'collection'))
                    OR (r.definition#>>'{event,name}' LIKE 'object.%' AND g ? 'prefix' AND
                       (r.definition#>>'{event,arguments,key}' IS NULL OR
                         starts_with(r.definition#>>'{event,arguments,key}',g->>'prefix'))))
            ) END AS store_readable
FROM notification_rules r JOIN installations i ON i.id=r.installation_id
JOIN documents d ON d.id=i.artifact_id AND d.kind='artifact' AND d.owner_id=i.owner_id
JOIN origins o ON o.id=d.origin_id AND o.origin=i.origin
LEFT JOIN promotions pr ON pr.artifact_id=d.id
LEFT JOIN builds b ON b.id=pr.active AND b.artifact_id=d.id AND b.status='succeeded'
LEFT JOIN documents c ON c.owner_id=i.owner_id AND c.kind='connection' AND c.id::text=r.connection_id
LEFT JOIN connection_oauth a ON a.owner_id=c.owner_id AND a.connection_id=c.id AND a.actor=i.actor
LEFT JOIN documents store ON store.owner_id=i.owner_id AND store.kind='store' AND r.connection_id='artifacts'
    AND store.id::text=r.definition#>>'{event,arguments,storeId}'
WHERE i.paired AND i.expires_at>now() AND i.actor NOT IN ('','public');
