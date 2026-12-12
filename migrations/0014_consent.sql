CREATE TABLE artifact_consents (
    actor text NOT NULL,
    artifact_id uuid NOT NULL,
    manifest jsonb NOT NULL,
    decision text NOT NULL CHECK (decision IN ('approved','denied','revoked')),
    updated_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY(actor,artifact_id)
);

CREATE TABLE runtime_handoffs (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    browser_hash bytea NOT NULL,
    origin text NOT NULL,
    build_id uuid NOT NULL REFERENCES builds ON DELETE CASCADE,
    preview boolean NOT NULL,
    destination text NOT NULL,
    expected_actor text,
    actor text,
    session_hash bytea REFERENCES browser_sessions ON DELETE CASCADE,
    code_hash bytea UNIQUE,
    expires_at timestamptz NOT NULL DEFAULT now()+interval '10 minutes'
);
CREATE INDEX runtime_handoff_expiry ON runtime_handoffs(expires_at);
CREATE UNIQUE INDEX launch_frame ON launches(sha256(uuid_send(id)));
ALTER TABLE installations ADD COLUMN foreground_session bytea REFERENCES browser_sessions ON DELETE SET NULL;
CREATE INDEX installation_foreground ON installations(foreground_session);
CREATE INDEX installation_actor ON installations(actor,artifact_id);
