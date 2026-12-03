-- What each workspace has granted a plugin it installed (ADR 0040): the
-- capabilities of the version it first installed, and any widening an
-- administrator approved since. A manifest that declares more than this
-- does not get it by being deployed: the worker holds the events a
-- workspace has not granted (in inbox_held below) until an administrator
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

-- Deliveries a workspace has not granted yet are held here, not in the
-- broker: one durable broker consumer serves every workspace, so events left
-- pending there would in time stop it for workspaces that did grant them.
-- A held event is released, exactly once, in the transaction that applies
-- or skips it once its workspace grants it or stops running the plugin.
CREATE TABLE inbox_held (
    tenant_id uuid NOT NULL REFERENCES tenants(id) ON DELETE RESTRICT,
    plugin_id text NOT NULL,
    consumer_id text NOT NULL,
    event_id uuid NOT NULL,
    event_type text NOT NULL,
    subject text NOT NULL,
    payload bytea NOT NULL,
    held_at timestamptz NOT NULL DEFAULT now(),
    -- A release that fails waits before it is tried again, so one
    -- workspace's failing events cannot fill every release pass.
    release_attempts integer NOT NULL DEFAULT 0 CHECK (release_attempts >= 0),
    next_release_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, consumer_id, event_id),
    CONSTRAINT inbox_held_consumer_in_plugin
      CHECK (left(consumer_id, octet_length(plugin_id) + 1) = plugin_id || '.')
);

-- Releases look up a workspace's held events of the granted types.
CREATE INDEX inbox_held_release
  ON inbox_held (tenant_id, consumer_id, event_type, next_release_at);

ALTER TABLE inbox_held ENABLE ROW LEVEL SECURITY;
ALTER TABLE inbox_held FORCE ROW LEVEL SECURITY;

CREATE POLICY inbox_held_tenant_isolation
ON inbox_held
TO platform_app
USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid)
WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid);

-- A plugin's transaction holds and releases only its own consumers' events:
-- the plugin is compared exactly, so a plugin whose id is a prefix of
-- another's cannot reach the other's events.
CREATE POLICY inbox_held_plugin_context
ON inbox_held
AS RESTRICTIVE
TO platform_app
USING (plugin_id = nullif(current_setting('app.plugin_id', true), ''))
WITH CHECK (plugin_id = nullif(current_setting('app.plugin_id', true), ''));

CREATE POLICY inbox_held_migrator_management
ON inbox_held
TO platform_migrator
USING (true)
WITH CHECK (true);

REVOKE ALL ON inbox_held FROM platform_app;
GRANT SELECT, INSERT, DELETE ON inbox_held TO platform_app;

-- The worker's one cross-tenant read of held deliveries: a consumer's
-- oldest events, due for release, whose workspace has since granted them
-- or no longer runs the plugin. It starts from the plugin's installations
-- and looks up only the granted event types, so events a workspace never
-- grants are not scanned. Releasing each goes through the gate again, in
-- the tenant's own transaction.
CREATE FUNCTION platform_ready_held_deliveries(
    p_plugin_id text,
    p_consumer_id text,
    p_limit integer
)
RETURNS TABLE (tenant_id uuid, event_id uuid, subject text, payload bytea)
LANGUAGE sql
STABLE
SECURITY DEFINER
SET search_path = pg_catalog, public, pg_temp
AS $$
    SELECT held.tenant_id, held.event_id, held.subject, held.payload
    FROM public.tenant_plugin_installations AS installation
    JOIN public.inbox_held AS held
      ON held.tenant_id = installation.tenant_id
     AND held.plugin_id = installation.plugin_id
     AND held.consumer_id = p_consumer_id
    WHERE installation.plugin_id = p_plugin_id
      AND held.next_release_at <= now()
      AND (
        installation.state <> 'enabled'
        OR held.event_type IN (
          SELECT jsonb_array_elements_text(installation.granted_capabilities -> 'event_consume')
          WHERE jsonb_typeof(installation.granted_capabilities -> 'event_consume') = 'array'
        )
      )
    ORDER BY held.held_at, held.event_id
    LIMIT greatest(least(p_limit, 1000), 0)
$$;

-- A release that did not complete waits, doubling from a minute up to an
-- hour, before the next pass tries it again.
CREATE FUNCTION platform_postpone_held_delivery(
    p_plugin_id text,
    p_consumer_id text,
    p_tenant_id uuid,
    p_event_id uuid
)
RETURNS void
LANGUAGE sql
SECURITY DEFINER
SET search_path = pg_catalog, public, pg_temp
AS $$
    UPDATE public.inbox_held
    SET release_attempts = least(release_attempts + 1, 1000000),
        next_release_at = now() + least(
          interval '1 minute' * power(2, least(release_attempts, 6)),
          interval '1 hour'
        )
    WHERE tenant_id = p_tenant_id
      AND plugin_id = p_plugin_id
      AND consumer_id = p_consumer_id
      AND event_id = p_event_id
$$;

REVOKE ALL ON FUNCTION platform_ready_held_deliveries(text, text, integer) FROM PUBLIC;
REVOKE ALL ON FUNCTION platform_postpone_held_delivery(text, text, uuid, uuid) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION platform_ready_held_deliveries(text, text, integer) TO platform_worker;
GRANT EXECUTE ON FUNCTION platform_postpone_held_delivery(text, text, uuid, uuid) TO platform_worker;
