-- Quick actions offered only while one of the object's picklists holds
-- some values (ADR 0032, ADR 0041 §7), and the quick actions and
-- validation rules a plugin's manifest declares, which the plugin keeps in
-- line with its manifest. Both tables already carry tenant_id with forced
-- row-level security; the new columns change neither.
ALTER TABLE quick_actions
    ADD COLUMN offered_when jsonb
        CHECK (offered_when IS NULL OR jsonb_typeof(offered_when) = 'object'),
    ADD COLUMN owner_plugin text;

ALTER TABLE validation_rules
    ADD COLUMN owner_plugin text;
