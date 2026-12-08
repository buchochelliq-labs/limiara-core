-- Device battery summaries (docs/operations/battery.md, "Sharing with the
-- workspace"): a phone whose member turned sharing on sends each day's
-- summary of what the app used, so administrators can compare devices.
-- A row holds measurements only: the day's totals, each marked action's
-- count, times and writes, and which app, operating system and phone made
-- them. It names no record, object, workspace data or person; the device
-- and its member come from the device's own row. Rows go with their
-- device, and after DEVICE_ENERGY_RETENTION_DAYS (90) days.
CREATE TABLE device_energy_days (
    tenant_id uuid NOT NULL REFERENCES tenants(id),
    device uuid NOT NULL,
    day date NOT NULL,
    received_at timestamptz NOT NULL,
    app_version text NOT NULL CHECK (app_version ~ '^[0-9A-Za-z.+_-]{0,32}$'),
    os_version text NOT NULL CHECK (os_version ~ '^[0-9A-Za-z.+_() -]{0,48}$'),
    model text NOT NULL CHECK (model ~ '^[0-9A-Za-z.,_ -]{0,48}$'),
    totals jsonb NOT NULL CHECK (jsonb_typeof(totals) = 'object'),
    actions jsonb NOT NULL CHECK (jsonb_typeof(actions) = 'array'),
    PRIMARY KEY (tenant_id, device, day),
    FOREIGN KEY (tenant_id, device) REFERENCES devices (tenant_id, id) ON DELETE CASCADE
);
CREATE INDEX device_energy_days_day_idx ON device_energy_days (tenant_id, day DESC, device);
CREATE INDEX device_energy_days_retention_idx ON device_energy_days (day);

ALTER TABLE device_energy_days ENABLE ROW LEVEL SECURITY;
ALTER TABLE device_energy_days FORCE ROW LEVEL SECURITY;
CREATE POLICY device_energy_days_tenant_isolation ON device_energy_days TO platform_app
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid)
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid);
CREATE POLICY device_energy_days_migrator_management ON device_energy_days TO platform_migrator
    USING (true) WITH CHECK (true);
REVOKE TRUNCATE ON device_energy_days FROM platform_app;

INSERT INTO permissions (id, description) VALUES
  ('devices.energy.read', 'See the battery summaries members'' devices share')
ON CONFLICT (id) DO NOTHING;

INSERT INTO role_permissions (tenant_id, role_id, permission_id)
SELECT r.tenant_id, r.id, 'devices.energy.read'
FROM roles r
WHERE r.tenant_id = '018f0000-0000-7000-8000-000000000001'
  AND r.id = '018f0000-0000-7000-8000-000000000201'
ON CONFLICT DO NOTHING;

-- Deletes days older than p_days (never fewer than the 90 days kept), and
-- every day of a revoked device or of a device whose member left, across
-- workspaces, in bounded batches.
-- The worker role has no privileges on the table; this routine is its only
-- access to it, and it returns a count.
CREATE FUNCTION platform_purge_device_energy(p_days integer, p_limit integer)
RETURNS bigint
LANGUAGE sql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
    WITH due AS (
        SELECT energy.tenant_id, energy.device, energy.day
        FROM public.device_energy_days AS energy
        JOIN public.devices AS device
          ON device.tenant_id = energy.tenant_id AND device.id = energy.device
        WHERE energy.day < current_date - greatest(p_days, 90)
           OR device.revoked_at IS NOT NULL
           OR NOT EXISTS (
                SELECT 1 FROM public.memberships AS membership
                WHERE membership.tenant_id = device.tenant_id
                  AND membership.user_id = device.user_id)
        ORDER BY energy.day
        LIMIT least(greatest(p_limit, 1), 5000)
        FOR UPDATE OF energy SKIP LOCKED
    ), deleted AS (
        DELETE FROM public.device_energy_days AS kept
        USING due
        WHERE kept.tenant_id = due.tenant_id AND kept.device = due.device AND kept.day = due.day
        RETURNING 1
    )
    SELECT count(*) FROM deleted
$$;

REVOKE ALL ON FUNCTION platform_purge_device_energy(integer, integer) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION platform_purge_device_energy(integer, integer) TO platform_worker;
