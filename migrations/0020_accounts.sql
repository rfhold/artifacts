-- Stop before recording any new migration so the old binary can restart to drain.
DO $$ BEGIN
    IF EXISTS (SELECT FROM builds WHERE status IN ('queued','running'))
       OR EXISTS (SELECT FROM pgmq.q_builds) THEN
        RAISE EXCEPTION 'Drain builds with the previous release before upgrading Artifacts';
    END IF;
END $$;

ALTER TABLE users
    ADD COLUMN platform_admin boolean NOT NULL DEFAULT false,
    ADD COLUMN suspended boolean NOT NULL DEFAULT false,
    ADD COLUMN account_revision integer NOT NULL DEFAULT 1,
    ADD COLUMN revoked_at timestamptz;

ALTER TABLE oidc_logins ADD COLUMN started_at timestamptz NOT NULL DEFAULT now();
CREATE INDEX browser_session_user ON browser_sessions(user_id);

CREATE TABLE account_audit (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    occurred_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    actor text NOT NULL REFERENCES users,
    target text NOT NULL REFERENCES users,
    action text NOT NULL CHECK (action IN ('bootstrap','promote','demote','suspend','reactivate','revoke')),
    revision integer NOT NULL,
    UNIQUE (target, revision)
);
