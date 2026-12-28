-- Each job is its own outbox entry. dispatch_at schedules publication;
-- available_at fences retries and serves as the current attempt's lease.
ALTER TABLE builds ADD COLUMN actor text,
    ADD COLUMN dispatch_at timestamptz NOT NULL DEFAULT now(),
    ADD COLUMN available_at timestamptz NOT NULL DEFAULT now();
ALTER TABLE notification_deliveries
    ADD COLUMN dispatch_at timestamptz NOT NULL DEFAULT now(),
    ADD COLUMN available_at timestamptz NOT NULL DEFAULT now();

-- The compiler fingerprint changed. Only the legacy worker can finish its builds.
DO $$ BEGIN
    IF EXISTS (SELECT FROM builds WHERE status IN ('queued','running'))
       OR EXISTS (SELECT FROM pgmq.q_builds) THEN
        RAISE EXCEPTION 'Drain builds with the previous release before JetStream cutover';
    END IF;
END $$;

UPDATE notification_deliveries d SET available_at=q.due, dispatch_at=q.due
FROM (
    SELECT message->>'id' AS id, greatest(now(),max(vt)) AS due
    FROM pgmq.q_notifications GROUP BY message->>'id'
) q WHERE d.id::text=q.id AND d.status='queued';

CREATE INDEX build_dispatch ON builds(dispatch_at,id) WHERE status IN ('queued','running');
CREATE INDEX notification_dispatch ON notification_deliveries(dispatch_at,id) WHERE status='queued';
