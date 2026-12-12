SELECT pgmq.create('notifications');

CREATE TABLE push_subscriptions (
    installation_id uuid PRIMARY KEY REFERENCES installations ON DELETE CASCADE,
    subscription jsonb NOT NULL,
    revision uuid NOT NULL DEFAULT gen_random_uuid()
);

CREATE TABLE notification_deliveries (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    installation_id uuid NOT NULL,
    rule_id text NOT NULL,
    dedup bytea NOT NULL,
    binding bytea NOT NULL,
    payload jsonb,
    status text NOT NULL DEFAULT 'queued'
        CHECK (status IN ('queued','sent','failed','stale','cancelled')),
    attempts integer NOT NULL DEFAULT 0,
    created_at timestamptz NOT NULL DEFAULT now(),
    finished_at timestamptz,
    FOREIGN KEY (installation_id, rule_id)
        REFERENCES notification_rules(installation_id,id) ON DELETE CASCADE,
    UNIQUE (installation_id, rule_id, dedup)
);
CREATE INDEX notification_delivery_expiry ON notification_deliveries(finished_at);
