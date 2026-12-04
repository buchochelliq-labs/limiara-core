-- The activity timeline records deletions and restores from the recycle
-- bin (migration 0009) as the worker projects them. Migration 0004 allowed
-- only created, updated and archived, so those entries failed and were
-- retried without end; a cutover (ADR 0035 §2) waits for every recent
-- change to be projected.
ALTER TABLE p_contacts.activity DROP CONSTRAINT activity_action_check;
ALTER TABLE p_contacts.activity
  ADD CONSTRAINT activity_action_check
  CHECK (action IN ('created', 'updated', 'archived', 'deleted', 'undeleted'));
