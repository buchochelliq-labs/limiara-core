-- The recycle-bin purge passes over what a turned-off plugin hides (ADR
-- 0055 §5): deleted records of an object out of service, their masters and
-- their details, and every deleted record tied to one of those in turn, as a
-- junction record ties its two masters. They come back only together. The
-- discovery routine leaves them out too: otherwise a workspace holding only
-- such records would be found on every pass and take the place of one with
-- records to purge.

-- A record's masters are found by the record; its details already were, by
-- `record_references_target_idx`.
CREATE INDEX record_references_record_idx
    ON record_references (tenant_id, record_id, field_id, target_id);

-- What the purge of one workspace leaves alone. The object store reads it
-- too, under its own role and row-level security. Its settings are for the
-- planner: where one workspace fills the table it expects each record to
-- have many details, and would read every reference for each record held.
CREATE FUNCTION platform_records_held_in_bin(p_tenant uuid)
RETURNS SETOF uuid
LANGUAGE sql
STABLE
SECURITY INVOKER
SET search_path = pg_catalog, public
SET enable_seqscan = off
SET jit = off
AS $$
  WITH RECURSIVE hiding (id) AS MATERIALIZED (
    SELECT o.id FROM object_definitions o WHERE o.tenant_id = p_tenant AND o.suspended),
  hidden_ties (id) AS MATERIALIZED (
    SELECT f.id FROM field_definitions f
    WHERE f.tenant_id = p_tenant AND f.field_type = 'master_detail'
      AND (f.object_id IN (SELECT hiding.id FROM hiding)
        OR f.reference_object_id IN (SELECT hiding.id FROM hiding))),
  held (id) AS (
    SELECT d.id FROM records d
    WHERE d.tenant_id = p_tenant AND d.deleted_at IS NOT NULL AND EXISTS (SELECT 1 FROM hiding)
      AND (d.object_id IN (SELECT hiding.id FROM hiding)
        OR EXISTS (SELECT 1 FROM record_references l WHERE l.tenant_id = p_tenant
          AND l.record_id = d.id AND l.field_id IN (SELECT hidden_ties.id FROM hidden_ties))
        OR EXISTS (SELECT 1 FROM record_references l WHERE l.tenant_id = p_tenant
          AND l.target_id = d.id AND l.field_id IN (SELECT hidden_ties.id FROM hidden_ties)))
    UNION
    SELECT n.id FROM held h
    CROSS JOIN LATERAL (
      SELECT m.field_id, m.target_id AS id FROM record_references m
      WHERE m.tenant_id = p_tenant AND m.record_id = h.id
      UNION ALL
      SELECT c.field_id, c.record_id FROM record_references c
      WHERE c.tenant_id = p_tenant AND c.target_id = h.id) l
    JOIN field_definitions f ON f.tenant_id = p_tenant AND f.id = l.field_id
      AND f.field_type = 'master_detail'
    JOIN records n ON n.tenant_id = p_tenant AND n.id = l.id AND n.deleted_at IS NOT NULL)
  SELECT held.id FROM held
$$;
REVOKE ALL ON FUNCTION platform_records_held_in_bin(uuid) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION platform_records_held_in_bin(uuid) TO platform_app, platform_worker;

-- What ties the records about to be removed to something hidden, or to
-- others in the bin, which each batch checks as it removes them. `OFFSET 0`
-- keeps the look at each record's references apart, so that it starts from
-- the record and not from every reference of a field.
CREATE FUNCTION platform_recycle_bin_ties(p_tenant uuid, p_records uuid[])
RETURNS TABLE (record_id uuid, other_id uuid, hidden boolean)
LANGUAGE sql
STABLE
SECURITY INVOKER
SET search_path = pg_catalog, public
SET enable_seqscan = off
SET jit = off
AS $$
  SELECT r.id, NULL::uuid, true
  FROM unnest(p_records) AS w (id)
  JOIN records r ON r.tenant_id = p_tenant AND r.id = w.id
  JOIN object_definitions o ON o.tenant_id = p_tenant AND o.id = r.object_id AND o.suspended
  UNION ALL
  SELECT w.id, CASE WHEN n.deleted_at IS NOT NULL THEN n.id END, o.suspended
  FROM unnest(p_records) AS w (id)
  CROSS JOIN LATERAL (
    (SELECT m.field_id, m.target_id AS id FROM record_references m
     WHERE m.tenant_id = p_tenant AND m.record_id = w.id OFFSET 0)
    UNION ALL
    (SELECT c.field_id, c.record_id FROM record_references c
     WHERE c.tenant_id = p_tenant AND c.target_id = w.id OFFSET 0)) l
  JOIN field_definitions f ON f.tenant_id = p_tenant AND f.id = l.field_id
    AND f.field_type = 'master_detail'
  JOIN records n ON n.tenant_id = p_tenant AND n.id = l.id
  JOIN object_definitions o ON o.tenant_id = p_tenant AND o.id = n.object_id
  WHERE n.deleted_at IS NOT NULL OR o.suspended
$$;
REVOKE ALL ON FUNCTION platform_recycle_bin_ties(uuid, uuid[]) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION platform_recycle_bin_ties(uuid, uuid[]) TO platform_app, platform_worker;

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
      -- Materialized, or the function runs for each record in the bin.
      WITH held (id) AS MATERIALIZED (SELECT public.platform_records_held_in_bin(t.id))
      SELECT 1 FROM records r
      WHERE r.tenant_id = t.id AND r.deleted_at IS NOT NULL AND r.deleted_at < p_before
        AND r.id NOT IN (SELECT held.id FROM held))
  ORDER BY t.id
  LIMIT least(greatest(p_limit, 1), 500)
$$;
