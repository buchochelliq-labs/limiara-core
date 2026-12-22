-- Allow Add to Contacts (ADR 0052 §2): whether members may save a record's
-- person to their iPhone's own Contacts. Off by default, and never
-- undecided: a saved contact leaves Limiara, so it stays off until an
-- administrator turns it on.
ALTER TABLE workspace_settings
    ADD COLUMN contacts_export_ios boolean NOT NULL DEFAULT false;

-- Turning it on or off has a permission of its own (ADR 0052 §2), held by
-- the workspace administrator role by default.
INSERT INTO permissions (id, description)
VALUES ('contacts.export.manage', 'Allow or stop members saving a record''s person to their phone''s Contacts')
ON CONFLICT (id) DO NOTHING;
INSERT INTO role_permissions (tenant_id, role_id, permission_id)
SELECT r.tenant_id, r.id, 'contacts.export.manage' FROM roles r
WHERE r.tenant_id = '018f0000-0000-7000-8000-000000000001' AND r.id = '018f0000-0000-7000-8000-000000000201'
ON CONFLICT DO NOTHING;
