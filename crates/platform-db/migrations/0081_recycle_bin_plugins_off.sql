-- The recycle-bin purge passes over what a turned-off plugin hides (ADR
-- 0055 §5): deleted records of an object out of service, their masters and
-- their details, and every deleted record tied to one of those in turn, as a
-- junction record ties its two masters. They come back only together. The
-- discovery routine leaves them out too: otherwise a workspace holding only
-- such records would be found on every pass and take the place of one with
-- records to purge.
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
      WITH RECURSIVE held (id) AS (
        SELECT d.id FROM records d
        WHERE d.tenant_id = t.id AND d.deleted_at IS NOT NULL
          AND EXISTS (SELECT 1 FROM object_definitions o WHERE o.tenant_id = t.id AND o.suspended)
          AND (EXISTS (SELECT 1 FROM object_definitions o
              WHERE o.tenant_id = d.tenant_id AND o.id = d.object_id AND o.suspended)
            OR EXISTS (SELECT 1 FROM field_definitions f
              JOIN object_definitions o ON o.tenant_id = f.tenant_id
                AND o.id IN (f.object_id, f.reference_object_id) AND o.suspended
              JOIN record_references l ON l.tenant_id = f.tenant_id AND l.field_id = f.id
                AND (l.record_id = d.id OR l.target_id = d.id)
              WHERE f.tenant_id = d.tenant_id AND f.field_type = 'master_detail'))
        UNION
        SELECT n.id FROM held h
        JOIN record_references l ON l.tenant_id = t.id AND (l.record_id = h.id OR l.target_id = h.id)
        JOIN field_definitions f ON f.tenant_id = l.tenant_id AND f.id = l.field_id
          AND f.field_type = 'master_detail'
        JOIN records n ON n.tenant_id = l.tenant_id AND n.id IN (l.record_id, l.target_id)
          AND n.deleted_at IS NOT NULL)
      SELECT 1 FROM records r
      WHERE r.tenant_id = t.id AND r.deleted_at IS NOT NULL AND r.deleted_at < p_before
        AND r.id NOT IN (SELECT held.id FROM held))
  ORDER BY t.id
  LIMIT least(greatest(p_limit, 1), 500)
$$;
