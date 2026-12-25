-- The labels of a workspace's definitions in other languages (ADR 0042 §4):
-- one text per kind, target, key, language and source. Rows of source
-- `plugin` are written by the plugin installer alone, replaced by an
-- upgrade and removed with the plugin. `source_text` is the label each was
-- made for, so a definition that carries another label since is shown as
-- it is. A translation grants nothing: it is read only for a definition the
-- member already reads.
CREATE TABLE metadata_translations (
    tenant_id uuid NOT NULL REFERENCES tenants(id),
    kind text NOT NULL CHECK (kind IN
        ('object', 'field', 'quick_action', 'related_action', 'validation_rule', 'report')),
    target text NOT NULL CHECK (char_length(target) BETWEEN 1 AND 500),
    key text NOT NULL CHECK (char_length(key) BETWEEN 1 AND 300),
    language text NOT NULL CHECK (char_length(language) BETWEEN 2 AND 35),
    source text NOT NULL CHECK (source IN ('plugin', 'workspace')),
    plugin_id text,
    plugin_version text,
    source_text text,
    text text NOT NULL CHECK (char_length(text) BETWEEN 1 AND 1000),
    updated_at timestamptz NOT NULL,
    PRIMARY KEY (tenant_id, kind, target, key, language, source),
    CHECK ((source = 'plugin') =
        (plugin_id IS NOT NULL AND plugin_version IS NOT NULL AND source_text IS NOT NULL))
);

CREATE INDEX metadata_translations_language_idx
    ON metadata_translations (tenant_id, language);
CREATE INDEX metadata_translations_plugin_idx
    ON metadata_translations (tenant_id, plugin_id);

ALTER TABLE metadata_translations ENABLE ROW LEVEL SECURITY;
ALTER TABLE metadata_translations FORCE ROW LEVEL SECURITY;
CREATE POLICY metadata_translations_tenant_isolation ON metadata_translations TO platform_app
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid)
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid);
CREATE POLICY metadata_translations_migrator_management ON metadata_translations TO platform_migrator
    USING (true) WITH CHECK (true);
