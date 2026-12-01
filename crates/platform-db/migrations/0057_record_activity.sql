-- Record activity (ADR 0017, "Record activity"): one row per write to a
-- record, with what the write did and the version it left the record at,
-- written in the same transaction as the write. Field history keeps the
-- values of tracked fields only; activity keeps every write, whatever the
-- object and its fields track, so a record's timeline is complete and each
-- entry carries its version. It names no field and holds no value, so it
-- is read only through the engine, which applies record visibility.
-- Writes made before this migration have no rows; there is no backfill.
CREATE TABLE record_activity (
    tenant_id uuid NOT NULL REFERENCES tenants(id),
    id uuid NOT NULL,
    record_id uuid NOT NULL,
    object_id uuid NOT NULL,
    kind text NOT NULL CHECK (kind IN ('created', 'updated', 'archived', 'unarchived',
        'deleted', 'undeleted')),
    version bigint NOT NULL CHECK (version >= 1),
    changed_at timestamptz NOT NULL,
    changed_by uuid,
    correlation_id uuid,
    source_kind text CHECK (source_kind IN ('web', 'api_client', 'device', 'automation',
        'quick_action', 'assistant', 'import', 'system')),
    source_detail text CHECK (source_detail ~ '^[A-Za-z0-9_.:-]{1,64}$'),
    PRIMARY KEY (tenant_id, id),
    FOREIGN KEY (tenant_id, record_id) REFERENCES records(tenant_id, id) ON DELETE CASCADE,
    CONSTRAINT record_activity_source_detail_kind
        CHECK (source_detail IS NULL OR source_kind IS NOT NULL)
);
CREATE INDEX record_activity_record_idx
    ON record_activity (tenant_id, record_id, version DESC, id DESC);

ALTER TABLE record_activity ENABLE ROW LEVEL SECURITY;
ALTER TABLE record_activity FORCE ROW LEVEL SECURITY;
CREATE POLICY record_activity_tenant_isolation ON record_activity TO platform_app
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid)
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid);
CREATE POLICY record_activity_migrator_management ON record_activity TO platform_migrator
    USING (true) WITH CHECK (true);
-- Activity is append-only for the application; purging a record removes
-- its rows through the cascade, which runs with the owner's rights.
REVOKE UPDATE, DELETE, TRUNCATE ON record_activity FROM platform_app;
