-- Each member's own arrangement of an app's Today (ADR 0048 §5, slice 1):
-- the widgets in their order, each with its size, and the ones they hid,
-- per member and app. It grants nothing: it names widget ids the shell
-- matches against the widgets the app offers the member, and each widget
-- still runs as the member. A member reads and changes only their own
-- arrangement: the engine takes the member from the verified caller, never
-- from the request. The engine checks the JSON's shape and limits before
-- keeping it; the checks here only bound it.
CREATE TABLE dashboard_layouts (
    tenant_id uuid NOT NULL REFERENCES tenants(id),
    user_id uuid NOT NULL,
    app_id text NOT NULL CHECK (char_length(app_id) BETWEEN 1 AND 200),
    widgets jsonb NOT NULL CHECK (jsonb_typeof(widgets) = 'array' AND jsonb_array_length(widgets) <= 30),
    hidden jsonb NOT NULL CHECK (jsonb_typeof(hidden) = 'array' AND jsonb_array_length(hidden) <= 30),
    updated_at timestamptz NOT NULL,
    PRIMARY KEY (tenant_id, user_id, app_id)
);

ALTER TABLE dashboard_layouts ENABLE ROW LEVEL SECURITY;
ALTER TABLE dashboard_layouts FORCE ROW LEVEL SECURITY;
CREATE POLICY dashboard_layouts_tenant_isolation ON dashboard_layouts TO platform_app
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid)
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid);
CREATE POLICY dashboard_layouts_migrator_management ON dashboard_layouts TO platform_migrator
    USING (true) WITH CHECK (true);
