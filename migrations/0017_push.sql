CREATE TABLE notification_proposals (
    installation_id uuid PRIMARY KEY REFERENCES installations ON DELETE CASCADE,
    challenge uuid NOT NULL DEFAULT gen_random_uuid(),
    actor text NOT NULL,
    build_id uuid NOT NULL,
    definition jsonb NOT NULL,
    purpose text NOT NULL,
    connection_id text NOT NULL,
    target jsonb,
    expires_at timestamptz NOT NULL DEFAULT now()+interval '5 minutes'
);

ALTER TABLE notification_deliveries ADD COLUMN claimed_at timestamptz;

CREATE FUNCTION discard_notification_proposal() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    DELETE FROM notification_proposals WHERE installation_id=OLD.id;
    RETURN NEW;
END $$;
CREATE TRIGGER discard_notification_proposal AFTER UPDATE OF actor,paired ON installations
    FOR EACH ROW WHEN (OLD.actor IS DISTINCT FROM NEW.actor OR NOT NEW.paired)
    EXECUTE FUNCTION discard_notification_proposal();
