CREATE EXTENSION IF NOT EXISTS pgmq;
SELECT pgmq.create('builds');

CREATE TABLE origins (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    origin text NOT NULL UNIQUE
);
CREATE UNIQUE INDEX origin_authority ON origins (split_part(origin, '://', 2));
ALTER TABLE documents ADD COLUMN origin_id uuid GENERATED ALWAYS AS
    (CASE WHEN kind='artifact' THEN nullif(body->>'originId','')::uuid END) STORED
    UNIQUE REFERENCES origins;

CREATE TABLE artifact_imports (
    consumer uuid NOT NULL,
    dependency uuid NOT NULL,
    PRIMARY KEY (consumer, dependency)
);
CREATE INDEX imported_by ON artifact_imports(dependency);

CREATE TABLE builds (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    artifact_id uuid NOT NULL,
    version int NOT NULL CHECK (version > 0),
    shell_id text NOT NULL,
    digest text NOT NULL,
    status text NOT NULL DEFAULT 'queued' CHECK (status IN ('queued','running','failed','cancelled','succeeded')),
    attempt int NOT NULL DEFAULT 0,
    cached boolean NOT NULL DEFAULT false,
    created_at timestamptz NOT NULL DEFAULT now(),
    started_at timestamptz,
    finished_at timestamptz,
    error text NOT NULL DEFAULT '',
    output text
);
CREATE INDEX build_history ON builds(artifact_id, created_at DESC, id DESC);
CREATE INDEX build_cache ON builds(digest) WHERE status='succeeded';
CREATE TABLE build_logs (
    seq bigserial PRIMARY KEY,
    build_id uuid NOT NULL REFERENCES builds ON DELETE CASCADE,
    attempt int NOT NULL,
    stream text NOT NULL,
    content text NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX log_cursor ON build_logs(build_id, seq);
CREATE TABLE promotions (
    artifact_id uuid PRIMARY KEY,
    pending uuid REFERENCES builds,
    active uuid REFERENCES builds
);
