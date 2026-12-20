-- A member's appearance in a workspace (ADR 0047 §8): the theme and the
-- mode they chose, one row per member, so the choice follows them to their
-- other browsers and devices. `theme` is a theme id (`original` or
-- `<plugin>:<name>`), or NULL for the workspace's default; it is kept when
-- the theme is no longer offered, so it comes back if the theme does. The
-- row goes when the membership does. A member reads and changes only their
-- own row: the API takes the member from the session, never from the
-- request.
CREATE TABLE member_appearance (
    tenant_id uuid NOT NULL REFERENCES tenants(id),
    user_id uuid NOT NULL,
    theme text CHECK (char_length(theme) BETWEEN 1 AND 300),
    mode text NOT NULL CHECK (mode IN ('system', 'light', 'dark')),
    updated_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, user_id),
    FOREIGN KEY (tenant_id, user_id) REFERENCES memberships (tenant_id, user_id) ON DELETE CASCADE
);

ALTER TABLE member_appearance ENABLE ROW LEVEL SECURITY;
ALTER TABLE member_appearance FORCE ROW LEVEL SECURITY;
CREATE POLICY member_appearance_tenant_isolation ON member_appearance TO platform_app
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid)
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid);
CREATE POLICY member_appearance_migrator_management ON member_appearance TO platform_migrator
    USING (true) WITH CHECK (true);
