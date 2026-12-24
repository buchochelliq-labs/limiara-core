-- Deleting for good and emptying the recycle bin (ADR 0056 §5) ask which
-- details in the bin go with a master that is there too, and which records
-- wait for a master of theirs. Row-level security applies, as the function
-- runs as its caller. Its settings are for the planner, as those of
-- platform_recycle_bin_ties: where one workspace fills the table it expects
-- each record to have many details, and would read every reference. The
-- fields are read once, first, so that the ties are not read again for each.
CREATE FUNCTION platform_recycle_bin_details(p_tenant uuid, p_records uuid[])
RETURNS TABLE (detail_id uuid, master_id uuid, master_deleted_at timestamptz)
LANGUAGE sql
STABLE
SECURITY INVOKER
SET search_path = pg_catalog, public
SET enable_seqscan = off
SET jit = off
AS $$
  SELECT DISTINCT d.id, m.id, m.deleted_at
  FROM unnest(p_records) AS w (id)
  CROSS JOIN LATERAL (
    (SELECT r.field_id, r.record_id, r.target_id FROM record_references r
     WHERE r.tenant_id = p_tenant AND r.record_id = w.id OFFSET 0)
    UNION ALL
    (SELECT r.field_id, r.record_id, r.target_id FROM record_references r
     WHERE r.tenant_id = p_tenant AND r.target_id = w.id OFFSET 0)) l
  JOIN records d ON d.tenant_id = p_tenant AND d.id = l.record_id AND d.deleted_at IS NOT NULL
  JOIN records m ON m.tenant_id = p_tenant AND m.id = l.target_id AND m.deleted_at IS NOT NULL
  WHERE l.field_id = ANY (ARRAY(
    SELECT f.id FROM field_definitions f
    WHERE f.tenant_id = p_tenant AND f.field_type = 'master_detail'))
$$;
REVOKE ALL ON FUNCTION platform_recycle_bin_details(uuid, uuid[]) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION platform_recycle_bin_details(uuid, uuid[]) TO platform_app, platform_worker;
