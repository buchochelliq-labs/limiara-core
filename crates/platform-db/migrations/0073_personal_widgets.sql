-- Each member's own widgets on an app's Today (ADR 0048 §3-§5, slice 1): a
-- Count, List or Next widget made with the builder, kept as the record
-- query it wrote and never its results. It grants nothing: the engine
-- keeps one only when its query plans for the member, and plans it again
-- as the member every time it is shown. A member reads and changes only
-- their own: the engine takes the member from the verified caller, never
-- from the request. The engine checks shape and limits before keeping a
-- widget; the checks here only bound it.
CREATE TABLE personal_widgets (
    tenant_id uuid NOT NULL REFERENCES tenants(id),
    id uuid NOT NULL,
    user_id uuid NOT NULL,
    app_id text NOT NULL CHECK (char_length(app_id) BETWEEN 1 AND 200),
    kind text NOT NULL CHECK (kind IN ('count', 'list', 'next')),
    label text NOT NULL CHECK (char_length(label) BETWEEN 1 AND 80),
    query text NOT NULL CHECK (char_length(query) BETWEEN 1 AND 4000),
    fields jsonb NOT NULL CHECK (jsonb_typeof(fields) = 'array' AND jsonb_array_length(fields) <= 3),
    compare jsonb CHECK (compare IS NULL OR jsonb_typeof(compare) = 'object'),
    created_at timestamptz NOT NULL,
    updated_at timestamptz NOT NULL,
    PRIMARY KEY (tenant_id, id)
);

CREATE INDEX personal_widgets_member_app
    ON personal_widgets (tenant_id, user_id, app_id, created_at);

ALTER TABLE personal_widgets ENABLE ROW LEVEL SECURITY;
ALTER TABLE personal_widgets FORCE ROW LEVEL SECURITY;
CREATE POLICY personal_widgets_tenant_isolation ON personal_widgets TO platform_app
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid)
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid);
CREATE POLICY personal_widgets_migrator_management ON personal_widgets TO platform_migrator
    USING (true) WITH CHECK (true);
