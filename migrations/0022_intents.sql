CREATE TABLE intents (
    key uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    owner_id text NOT NULL,
    actor text NOT NULL CHECK (actor NOT IN ('', 'public')),
    artifact_id uuid NOT NULL,
    id text NOT NULL,
    revision integer NOT NULL DEFAULT 1,
    definition jsonb NOT NULL,
    purpose text NOT NULL,
    grant_id uuid NOT NULL,
    status text NOT NULL CHECK (status IN ('active','paused','finished','cancelled')),
    pause_reason text,
    next_ms bigint,
    snooze_ms bigint,
    remaining_ms bigint,
    cursor bigint,
    count integer NOT NULL DEFAULT 0,
    last_outcome text,
    check_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE(owner_id,actor,artifact_id,id)
);
CREATE INDEX intent_deadlines ON intents (owner_id,(coalesce(snooze_ms,next_ms))) WHERE status='active';
CREATE INDEX intent_checks ON intents (check_at) WHERE status='active';
CREATE INDEX intent_tasks ON intents (owner_id,(definition->'task'))
    WHERE definition ? 'task' AND status<>'cancelled';

-- Replacing an expired endpoint cannot authorize the old rules.
ALTER TABLE notification_rules DROP CONSTRAINT notification_rules_paused_check,
    ADD CONSTRAINT notification_rules_paused_check
    CHECK (paused IN ('review','reconnect','removed','revoked','expired'));
UPDATE notification_rules r SET paused='expired',cursor=NULL,updated_at=clock_timestamp()
WHERE NOT EXISTS (SELECT FROM push_subscriptions s WHERE s.installation_id=r.installation_id);

CREATE TABLE intent_proposals (
    installation_id uuid PRIMARY KEY REFERENCES installations ON DELETE CASCADE,
    challenge uuid NOT NULL DEFAULT gen_random_uuid(),
    actor text NOT NULL,
    build_id uuid NOT NULL,
    request jsonb NOT NULL,
    definition jsonb NOT NULL,
    purpose text NOT NULL,
    expires_at timestamptz NOT NULL DEFAULT now()+interval '5 minutes'
);
CREATE TABLE intent_devices (
    intent uuid REFERENCES intents ON DELETE CASCADE,
    installation_id uuid REFERENCES push_subscriptions ON DELETE CASCADE,
    enrollment uuid NOT NULL,
    grant_id uuid NOT NULL,
    PRIMARY KEY(intent,installation_id)
);
CREATE FUNCTION discard_intent_proposal() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    DELETE FROM intent_proposals WHERE installation_id=OLD.id;
    RETURN NEW;
END $$;
CREATE TRIGGER discard_intent_proposal AFTER UPDATE OF actor,paired ON installations
    FOR EACH ROW WHEN (OLD.actor IS DISTINCT FROM NEW.actor OR NOT NEW.paired)
    EXECUTE FUNCTION discard_intent_proposal();
CREATE TABLE intent_occurrences (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    intent uuid NOT NULL REFERENCES intents ON DELETE CASCADE,
    revision integer NOT NULL,
    grant_id uuid NOT NULL,
    scheduled_ms bigint NOT NULL,
    source text NOT NULL,
    outcome text NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE(intent,revision,source)
);
CREATE INDEX intent_history ON intent_occurrences(intent,created_at DESC);
CREATE INDEX intent_retention ON intent_occurrences(created_at);
CREATE TABLE intent_waits (
    intent uuid REFERENCES intents ON DELETE CASCADE,
    record_id text NOT NULL,
    event_seq bigint NOT NULL,
    due_ms bigint NOT NULL,
    PRIMARY KEY(intent,record_id)
);
ALTER TABLE notification_deliveries ADD COLUMN occurrence uuid
    REFERENCES intent_occurrences ON DELETE CASCADE,
    ADD CONSTRAINT intent_delivery_kind CHECK (occurrence IS NULL OR rule_id IS NULL);
CREATE INDEX intent_receipts ON notification_deliveries (occurrence) WHERE occurrence IS NOT NULL;

CREATE FUNCTION intent_receipt_valid(d notification_deliveries) RETURNS boolean
LANGUAGE sql STABLE AS $$
    SELECT d.occurrence IS NULL OR EXISTS (
        SELECT FROM intent_occurrences o JOIN intents t ON t.key=o.intent
        JOIN intent_devices e ON e.intent=t.key AND e.installation_id=d.installation_id
        JOIN installations i ON i.id=e.installation_id AND i.artifact_id=t.artifact_id
        JOIN users u ON u.id=t.actor AND NOT u.suspended
        WHERE o.id=d.occurrence AND o.revision=t.revision AND o.grant_id=t.grant_id
          AND d.binding=uuid_send(e.grant_id) AND d.enrollment=e.enrollment
          AND t.actor=d.actor AND i.actor=d.actor AND i.owner_id=t.owner_id
          AND t.status IN ('active','finished')
    )
$$;

CREATE FUNCTION fence_intent() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    DELETE FROM intent_waits WHERE intent=OLD.key;
    IF NEW.status='cancelled' OR (NEW.status='paused' AND NEW.pause_reason<>'user') THEN
        DELETE FROM intent_devices WHERE intent=OLD.key;
    END IF;
    UPDATE notification_deliveries d SET status='cancelled',payload=NULL,finished_at=now()
    FROM intent_occurrences o WHERE o.intent=OLD.key AND o.id=d.occurrence AND d.status='queued';
    RETURN NEW;
END $$;
CREATE TRIGGER fence_intent_revision AFTER UPDATE OF revision ON intents
    FOR EACH ROW WHEN (NEW.revision<>OLD.revision) EXECUTE FUNCTION fence_intent();

-- A reopened or recreated task needs a fresh reminder, even if the worker
-- never observed its completed or deleted state.
CREATE FUNCTION cancel_task_intents() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
    task jsonb := jsonb_build_object('storeId',NEW.event->'storeId',
        'collection',NEW.event->'collection','id',NEW.event->'recordId');
BEGIN
    WITH cancelled AS (
        UPDATE intents SET status='cancelled',revision=revision+1,last_outcome='cancelled',
            pause_reason=CASE WHEN NEW.event->>'name'='record.deleted' THEN 'deleted' ELSE 'completed' END,
            remaining_ms=NULL,updated_at=now()
        WHERE owner_id=NEW.owner_id AND definition ? 'task' AND definition->'task'=task
            AND status<>'cancelled'
        RETURNING key,revision-1 AS prior_revision,grant_id
    )
    INSERT INTO intent_occurrences(intent,revision,grant_id,scheduled_ms,source,outcome)
        SELECT key,prior_revision,grant_id,floor(extract(epoch FROM NEW.created_at)*1000)::bigint,
            'task:' || NEW.seq,'cancelled' FROM cancelled;
    DELETE FROM intent_proposals p USING installations i WHERE p.installation_id=i.id
        AND i.owner_id=NEW.owner_id AND p.definition->'task'=task;
    RETURN NULL;
END $$;
CREATE TRIGGER cancel_task_intents AFTER INSERT ON store_events
    FOR EACH ROW WHEN (NEW.event->>'name'='record.deleted' OR
        (NEW.event->>'name' IN ('record.created','record.updated')
            AND NEW.event#>'{after,completed}'='true'::jsonb
            AND NEW.event#>'{before,completed}' IS DISTINCT FROM 'true'::jsonb))
    EXECUTE FUNCTION cancel_task_intents();

CREATE FUNCTION revoke_intents() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_TABLE_NAME='users' THEN
        DELETE FROM intent_proposals WHERE actor=OLD.id;
        DELETE FROM intent_devices e USING intents t WHERE t.key=e.intent AND t.actor=OLD.id;
        UPDATE intents SET status=CASE WHEN status='finished' THEN status ELSE 'paused' END,
            pause_reason='revoked',revision=revision+1,last_outcome='paused',updated_at=now()
            WHERE actor=OLD.id AND status<>'cancelled';
    ELSE
        DELETE FROM intent_proposals p USING installations i WHERE p.installation_id=i.id
            AND p.actor=OLD.actor AND i.artifact_id=OLD.artifact_id;
        DELETE FROM intent_devices e USING intents t WHERE t.key=e.intent
            AND t.actor=OLD.actor AND t.artifact_id=OLD.artifact_id;
        UPDATE intents SET status=CASE WHEN status='finished' THEN status ELSE 'paused' END,
            pause_reason='revoked',revision=revision+1,
            last_outcome='paused',updated_at=now()
            WHERE actor=OLD.actor AND artifact_id=OLD.artifact_id AND status<>'cancelled';
    END IF;
    RETURN NULL;
END $$;
CREATE TRIGGER suspend_intents AFTER UPDATE OF suspended,revoked_at ON users
    FOR EACH ROW WHEN (NEW.suspended OR NEW.revoked_at IS DISTINCT FROM OLD.revoked_at)
    EXECUTE FUNCTION revoke_intents();
CREATE TRIGGER revoke_intent_consent AFTER UPDATE OF decision ON artifact_consents
    FOR EACH ROW WHEN (NEW.decision<>'approved') EXECUTE FUNCTION revoke_intents();
CREATE TRIGGER delete_intent_consent AFTER DELETE ON artifact_consents
    FOR EACH ROW EXECUTE FUNCTION revoke_intents();

-- Check the offsets on both sides of a transition. Round-trip local times to
-- reject gaps, and pick the earlier instant in a fold.
CREATE FUNCTION intent_local(wall timestamp, zone text) RETURNS bigint
LANGUAGE sql STABLE STRICT AS $$
    SELECT (extract(epoch FROM min(candidate))*1000)::bigint FROM (
        SELECT (sample AT TIME ZONE zone)+(wall-sample) AS candidate
        FROM (VALUES(wall-interval '1 day'),(wall),(wall+interval '1 day')) s(sample)
    ) possible WHERE candidate AT TIME ZONE zone=wall
$$;

CREATE FUNCTION intent_cron(after_ms bigint, zone text, minutes int[], hours int[],
    days int[], months int[], weekdays int[], either_day boolean) RETURNS bigint
LANGUAGE plpgsql STABLE STRICT AS $$
DECLARE
    start_at timestamp := to_timestamp(after_ms/1000.0) AT TIME ZONE zone;
    d date;
    h int;
    m int;
    candidate bigint;
BEGIN
    FOR d IN SELECT start_at::date+n FROM generate_series(0, 366*8) n LOOP
        CONTINUE WHEN NOT extract(month FROM d)=ANY(months);
        IF either_day THEN
            CONTINUE WHEN NOT (extract(day FROM d)=ANY(days) OR extract(dow FROM d)=ANY(weekdays));
        ELSE
            CONTINUE WHEN NOT (extract(day FROM d)=ANY(days) AND extract(dow FROM d)=ANY(weekdays));
        END IF;
        FOREACH h IN ARRAY hours LOOP
            FOREACH m IN ARRAY minutes LOOP
                CONTINUE WHEN d+make_time(h,m,0)<=start_at;
                candidate := intent_local(d+make_time(h,m,0),zone);
                IF candidate>after_ms THEN RETURN candidate; END IF;
            END LOOP;
        END LOOP;
    END LOOP;
    RETURN NULL;
END $$;
