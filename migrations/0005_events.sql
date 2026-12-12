CREATE TABLE store_events (
    seq bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    owner_id text NOT NULL,
    event jsonb NOT NULL,
    created_at timestamptz NOT NULL DEFAULT clock_timestamp()
);
CREATE INDEX store_events_owner_seq ON store_events(owner_id, seq);
CREATE INDEX store_events_expiry ON store_events(created_at);

-- Keep the resume boundary even when retention removes every event.
CREATE TABLE store_event_floors (owner_id text PRIMARY KEY, seq bigint NOT NULL);
CREATE FUNCTION advance_store_event_floor() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    INSERT INTO store_event_floors
    SELECT owner_id, max(seq) FROM expired GROUP BY owner_id
    ON CONFLICT (owner_id) DO UPDATE SET seq = greatest(store_event_floors.seq, excluded.seq);
    RETURN NULL;
END $$;
CREATE TRIGGER store_event_expiry AFTER DELETE ON store_events
    REFERENCING OLD TABLE AS expired FOR EACH STATEMENT EXECUTE FUNCTION advance_store_event_floor();

CREATE FUNCTION store_item_fields(item jsonb, objects boolean) RETURNS jsonb
LANGUAGE plpgsql IMMUTABLE STRICT AS $$
DECLARE
    fields jsonb;
BEGIN
    IF objects THEN
        RETURN jsonb_strip_nulls(jsonb_build_object(
            'sha256', item->'data'->>'sha256', 'contentType', item->'data'->>'type',
            'size', item->'size', 'updatedAt', item->>'updatedAt'));
    END IF;
    -- Legacy editor rows may contain plain text or non-object JSON.
    BEGIN
        fields := (item->>'data')::jsonb;
    EXCEPTION WHEN data_exception THEN
        RETURN jsonb_build_object('value', item->'data');
    END;
    IF jsonb_typeof(fields) = 'object' THEN RETURN fields; END IF;
    RETURN jsonb_build_object('value', fields);
END $$;

CREATE FUNCTION record_store_changes() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
    objects boolean;
    delta record;
    changed jsonb;
    subject jsonb;
    action text;
BEGIN
    IF coalesce(NEW.kind, OLD.kind) <> 'store' THEN RETURN NULL; END IF;
    objects := coalesce(NEW.body, OLD.body)->>'kind' = 'objects';
    -- Sequence allocation alone does not order concurrent transaction commits.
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
        INSERT INTO store_events(owner_id, event)
        VALUES (coalesce(NEW.owner_id, OLD.owner_id), subject || jsonb_build_object(
            'id', gen_random_uuid(), 'name', action, 'timestamp', clock_timestamp(),
            'storeId', coalesce(NEW.id, OLD.id), 'before', delta.prior,
            'after', delta.next, 'changedFields', changed));
    END LOOP;
    RETURN NULL;
END $$;
CREATE TRIGGER store_changes AFTER INSERT OR UPDATE OR DELETE ON documents
    FOR EACH ROW EXECUTE FUNCTION record_store_changes();
