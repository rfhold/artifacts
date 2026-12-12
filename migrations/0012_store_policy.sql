-- Never interpret pre-policy client metadata as server attestations.
DO $$
BEGIN
    IF EXISTS (SELECT FROM documents d CROSS JOIN LATERAL
        jsonb_array_elements(d.body->'items') i
        WHERE d.kind='store' AND i ? 'guard') THEN
        RAISE EXCEPTION 'Legacy store items contain reserved guard metadata; operator review required';
    END IF;
END $$;

DROP INDEX store_name;
CREATE UNIQUE INDEX store_name ON documents (owner_id, principal, (body->>'name')) WHERE kind = 'store';

CREATE FUNCTION protect_store_policy() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF NEW.acl IS DISTINCT FROM OLD.acl OR NEW.principal IS DISTINCT FROM OLD.principal THEN
        -- Storage writes compare the document revision under FOR UPDATE.
        NEW.revision := greatest(NEW.revision, OLD.revision + 1);
        IF OLD.body->>'kind' = 'relational' AND EXISTS (
            SELECT FROM jsonb_array_elements(OLD.body->'items') i
            WHERE OLD.acl->'roles'->'collections'->(split_part(i->>'path','/',1))
                IS DISTINCT FROM NEW.acl->'roles'->'collections'->(split_part(i->>'path','/',1))
        ) THEN
            RAISE EXCEPTION 'Cannot replace scope rules for a populated collection';
        END IF;
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER protect_store_policy BEFORE UPDATE ON documents
    FOR EACH ROW WHEN (NEW.kind = 'store') EXECUTE FUNCTION protect_store_policy();

-- Keep historical access metadata separate from client-visible event JSON.
ALTER TABLE store_events ADD COLUMN guards jsonb;
CREATE INDEX store_event_identity ON store_events(owner_id, (event->>'id'));

CREATE FUNCTION store_guard_chain(body jsonb, path text) RETURNS jsonb
LANGUAGE plpgsql AS $$
DECLARE
    entry jsonb;
    chain jsonb := '[]';
    target text := path;
BEGIN
    WHILE target IS NOT NULL LOOP
        SELECT i INTO entry FROM jsonb_array_elements(body->'items') i WHERE i->>'path'=target;
        IF entry IS NULL OR jsonb_array_length(chain) >= 32 THEN RETURN NULL; END IF;
        chain := chain || jsonb_build_object('path',target,'guard',entry->'guard');
        target := entry->'guard'->>'parent';
    END LOOP;
    RETURN chain;
END $$;

CREATE OR REPLACE FUNCTION record_store_changes() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
    objects boolean;
    delta record;
    changed jsonb;
    subject jsonb;
    action text;
BEGIN
    IF coalesce(NEW.kind, OLD.kind) <> 'store' THEN RETURN NULL; END IF;
    objects := coalesce(NEW.body, OLD.body)->>'kind' = 'objects';
    PERFORM pg_advisory_xact_lock(7419005);
    FOR delta IN
        WITH previous AS (
            SELECT item->>'path' AS path, item FROM jsonb_array_elements(OLD.body->'items') item
        ), current_items AS (
            SELECT item->>'path' AS path, item FROM jsonb_array_elements(NEW.body->'items') item
        )
        SELECT NULL::text AS path, OLD.body->'schema' AS prior, NEW.body->'schema' AS next
        WHERE OLD.body->'schema' IS DISTINCT FROM NEW.body->'schema'
        UNION ALL
        SELECT path, store_item_fields(p.item, objects), store_item_fields(c.item, objects)
        FROM previous p FULL JOIN current_items c USING (path)
        WHERE p.item IS DISTINCT FROM c.item
        ORDER BY path NULLS FIRST
    LOOP
        CONTINUE WHEN delta.prior IS NOT DISTINCT FROM delta.next;
        IF delta.path IS NULL THEN
            action := 'schema.updated';
            subject := '{}'::jsonb;
        ELSE
            action := (CASE WHEN objects THEN 'object.' ELSE 'record.' END) ||
                CASE WHEN delta.prior IS NULL THEN 'created'
                     WHEN delta.next IS NULL THEN 'deleted' ELSE 'updated' END;
            subject := CASE WHEN objects THEN jsonb_build_object('key', delta.path)
                ELSE jsonb_build_object('collection', split_part(delta.path, '/', 1),
                    'recordId', substr(delta.path, strpos(delta.path, '/') + 1)) END;
        END IF;
        SELECT coalesce(jsonb_agg(field ORDER BY field), '[]') INTO changed
        FROM jsonb_object_keys(
            (CASE WHEN jsonb_typeof(delta.prior) = 'object' THEN delta.prior ELSE '{}' END) ||
            (CASE WHEN jsonb_typeof(delta.next) = 'object' THEN delta.next ELSE '{}' END)
        ) field WHERE delta.prior->field IS DISTINCT FROM delta.next->field;
        INSERT INTO store_events(owner_id, event, guards)
        VALUES (coalesce(NEW.owner_id, OLD.owner_id), subject || jsonb_build_object(
            'id', gen_random_uuid(), 'name', action, 'timestamp', clock_timestamp(),
            'storeId', coalesce(NEW.id, OLD.id), 'before', delta.prior,
            'after', delta.next, 'changedFields', changed),
            jsonb_build_array(
                CASE WHEN delta.prior IS NULL THEN '[]'::jsonb ELSE store_guard_chain(OLD.body,delta.path) END,
                CASE WHEN delta.next IS NULL THEN '[]'::jsonb ELSE store_guard_chain(NEW.body,delta.path) END));
    END LOOP;
    RETURN NULL;
END $$;
