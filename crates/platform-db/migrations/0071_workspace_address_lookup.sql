-- Whether address lookup is on, per platform (ADR 0046 §4.3): true is on,
-- false off, and NULL undecided, which keeps lookup off and lets the place
-- step ask the first time. Each platform is turned on by itself.
ALTER TABLE workspace_settings
    ADD COLUMN address_lookup_ios boolean,
    ADD COLUMN address_lookup_android boolean,
    ADD COLUMN address_lookup_web boolean;

-- Changing the workspace's map settings (ADR 0041 §12, ADR 0046 §4.3).
-- Whether address lookup is on is the first setting under it.
INSERT INTO permissions (id, description)
VALUES ('maps.settings.manage', 'Change the workspace''s map settings, such as whether address lookup is on')
ON CONFLICT (id) DO NOTHING;
INSERT INTO role_permissions (tenant_id, role_id, permission_id)
SELECT r.tenant_id, r.id, 'maps.settings.manage' FROM roles r
WHERE r.tenant_id = '018f0000-0000-7000-8000-000000000001' AND r.id = '018f0000-0000-7000-8000-000000000201'
ON CONFLICT DO NOTHING;
