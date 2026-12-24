-- The recycle-bin purge passes over what a turned-off plugin hides (ADR
-- 0055 §5): records of an object out of service, and masters with such
-- records among their details. The discovery routine leaves them out too:
-- otherwise a workspace holding only such records would be found on every
-- pass and take the place of one with records to purge.
CREATE OR REPLACE FUNCTION platform_due_recycle_bin_purges(p_before timestamptz, p_limit integer)
RETURNS TABLE (tenant_id uuid)
LANGUAGE sql
STABLE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
  SELECT t.id
  FROM tenants t
  WHERE EXISTS (
      SELECT 1 FROM records r
      WHERE r.tenant_id = t.id AND r.deleted_at IS NOT NULL AND r.deleted_at < p_before
        AND NOT EXISTS (
            SELECT 1 FROM object_definitions o
            WHERE o.tenant_id = r.tenant_id AND o.id = r.object_id AND o.suspended)
        AND NOT EXISTS (
            SELECT 1 FROM record_references l
            JOIN field_definitions f ON f.tenant_id = l.tenant_id AND f.id = l.field_id
              AND f.field_type = 'master_detail'
            JOIN object_definitions o ON o.tenant_id = f.tenant_id AND o.id = f.object_id
              AND o.suspended
            WHERE l.tenant_id = r.tenant_id AND l.target_id = r.id))
  ORDER BY t.id
  LIMIT least(greatest(p_limit, 1), 500)
$$;
