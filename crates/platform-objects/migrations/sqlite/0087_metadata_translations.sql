-- The labels of a workspace's definitions in other languages (ADR 0042 §4):
-- one text per kind, target, key, language and source. Rows of source
-- plugin are written by the plugin installer alone, replaced by an upgrade
-- and removed with the plugin. source_text is the label each was made for,
-- so a definition that carries another label since is shown as it is.
CREATE TABLE metadata_translations (
  tenant_id TEXT NOT NULL,
  kind TEXT NOT NULL CHECK (kind IN
    ('object', 'field', 'quick_action', 'related_action', 'validation_rule', 'report')),
  target TEXT NOT NULL CHECK (length(target) BETWEEN 1 AND 500),
  key TEXT NOT NULL CHECK (length(key) BETWEEN 1 AND 300),
  language TEXT NOT NULL CHECK (length(language) BETWEEN 2 AND 35),
  source TEXT NOT NULL CHECK (source IN ('plugin', 'workspace')),
  plugin_id TEXT,
  plugin_version TEXT,
  source_text TEXT,
  text TEXT NOT NULL CHECK (length(text) BETWEEN 1 AND 1000),
  updated_at TEXT NOT NULL,
  PRIMARY KEY (tenant_id, kind, target, key, language, source),
  CHECK ((source = 'plugin') =
    (plugin_id IS NOT NULL AND plugin_version IS NOT NULL AND source_text IS NOT NULL))
);
CREATE INDEX metadata_translations_language_idx ON metadata_translations (tenant_id, language);
CREATE INDEX metadata_translations_plugin_idx ON metadata_translations (tenant_id, plugin_id);
