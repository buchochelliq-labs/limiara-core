-- The workspace's default theme (ADR 0047 §8): the theme members see until
-- they choose one. A theme id (`<plugin>:<name>`), or NULL for the built-in
-- theme. It is kept when its plugin is disabled, and the built-in theme
-- shows until it comes back.
ALTER TABLE workspace_settings
    ADD COLUMN default_theme text CHECK (default_theme IS NULL OR char_length(default_theme) BETWEEN 1 AND 300);

-- Changing the workspace's own settings (ADR 0047 §9, ADR 0042 §1). The
-- default theme is the first setting under it.
INSERT INTO permissions (id, description)
VALUES ('workspace.settings.manage', 'Change the workspace''s settings, such as its default theme')
ON CONFLICT (id) DO NOTHING;
INSERT INTO role_permissions (tenant_id, role_id, permission_id)
SELECT r.tenant_id, r.id, 'workspace.settings.manage' FROM roles r
WHERE r.tenant_id = '018f0000-0000-7000-8000-000000000001' AND r.id = '018f0000-0000-7000-8000-000000000201'
ON CONFLICT DO NOTHING;
