CREATE FUNCTION revoke_remote_rules() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF OLD.status='authorized' AND (TG_OP='DELETE' OR NEW.status IS DISTINCT FROM 'authorized') THEN
        DELETE FROM notification_rules WHERE connection_id=OLD.connection_id::text
            AND installation_id IN (SELECT id FROM installations WHERE owner_id=OLD.owner_id);
    END IF;
    RETURN NULL;
END $$;
CREATE TRIGGER revoke_remote_notifications AFTER DELETE OR UPDATE OF status ON connection_oauth
    FOR EACH ROW EXECUTE FUNCTION revoke_remote_rules();

CREATE UNIQUE INDEX push_endpoint ON push_subscriptions (md5(subscription->>'endpoint'));
