ALTER TABLE builds ADD COLUMN endpoint_abi integer;

CREATE TABLE endpoint_invocations (
    id uuid PRIMARY KEY,
    actor text NOT NULL,
    artifact_id uuid NOT NULL,
    build_id uuid NOT NULL,
    tool text NOT NULL,
    started_at timestamptz NOT NULL DEFAULT now(),
    completed_at timestamptz
);
CREATE INDEX endpoint_invocations_actor ON endpoint_invocations(actor, artifact_id, started_at DESC);
