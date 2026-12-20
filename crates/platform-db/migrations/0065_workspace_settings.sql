-- Workspace settings the engine keeps (ADR 0045 E2): the time zone in
-- which TODAY and the other relative dates of queries, lookup filters and
-- formulas are worked out. No row, or no time zone, uses the system's.
CREATE TABLE workspace_settings (
    tenant_id uuid NOT NULL PRIMARY KEY REFERENCES tenants(id),
    time_zone text CHECK (time_zone IS NULL OR length(time_zone) BETWEEN 1 AND 64),
    version bigint NOT NULL DEFAULT 1 CHECK (version >= 1),
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid
);

ALTER TABLE workspace_settings ENABLE ROW LEVEL SECURITY;
ALTER TABLE workspace_settings FORCE ROW LEVEL SECURITY;
CREATE POLICY workspace_settings_tenant_isolation ON workspace_settings TO platform_app
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid)
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid);
CREATE POLICY workspace_settings_migrator_management ON workspace_settings TO platform_migrator
    USING (true) WITH CHECK (true);
