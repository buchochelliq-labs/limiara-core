-- What each workspace has granted a plugin it installed (ADR 0040): the
-- capabilities of the version it first installed, and any widening an
-- administrator approved since. A manifest that declares more than this
-- does not get it by being deployed: the worker holds the events of a
-- consumer whose events are not all granted until an administrator
-- approves them.
ALTER TABLE tenant_plugin_installations
  ADD COLUMN IF NOT EXISTS granted_capabilities jsonb;

-- Existing installations keep what their installed version declares as
-- this migration runs, before the release's manifests are registered.
UPDATE tenant_plugin_installations installation
SET granted_capabilities = COALESCE(version.manifest -> 'capabilities', '{}'::jsonb)
FROM plugin_versions version
WHERE version.plugin_id = installation.plugin_id
  AND version.version = installation.active_version
  AND installation.granted_capabilities IS NULL;

UPDATE tenant_plugin_installations
SET granted_capabilities = '{}'::jsonb
WHERE granted_capabilities IS NULL;

ALTER TABLE tenant_plugin_installations
  ALTER COLUMN granted_capabilities SET DEFAULT '{}'::jsonb,
  ALTER COLUMN granted_capabilities SET NOT NULL,
  ADD CONSTRAINT tenant_plugin_granted_capabilities_object
    CHECK (jsonb_typeof(granted_capabilities) = 'object');
