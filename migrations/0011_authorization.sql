CREATE TABLE mcp_clients (
    client_id text PRIMARY KEY,
    metadata jsonb NOT NULL
);

-- One approval per authorization request. Only credential digests reach disk.
CREATE TABLE mcp_grants (
    id uuid PRIMARY KEY,
    user_id text NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    client_id text NOT NULL,
    redirect_uri text NOT NULL,
    resource text NOT NULL,
    scopes text[] NOT NULL,
    challenge text NOT NULL,
    allow_refresh boolean NOT NULL,
    client_state text,
    consent_hash bytea UNIQUE,
    code_hash bytea UNIQUE,
    refresh_hash bytea UNIQUE,
    access_hash bytea UNIQUE,
    access_expires_at timestamptz,
    expires_at timestamptz NOT NULL,
    CHECK (num_nonnulls(consent_hash, code_hash, access_hash) = 1),
    CHECK (refresh_hash IS NULL OR (access_hash IS NOT NULL AND allow_refresh))
);
CREATE INDEX mcp_grants_expiry ON mcp_grants(expires_at);
CREATE INDEX mcp_grants_user ON mcp_grants(user_id);

CREATE TABLE mcp_spent_refresh (
    digest bytea PRIMARY KEY,
    grant_id uuid NOT NULL REFERENCES mcp_grants(id) ON DELETE CASCADE
);
CREATE INDEX mcp_spent_grant ON mcp_spent_refresh(grant_id);
