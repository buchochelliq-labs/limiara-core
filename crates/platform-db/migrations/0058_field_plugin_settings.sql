-- Plugin settings on fields ("Plugin settings" in docs/api/objects.md): a
-- JSON object that the plugin which declared a field's object keeps for
-- the field, such as how a plugin's older API presented it. The engine
-- stores it and never reads it; only that plugin's own routes and the
-- migrator write it, and it is never sent to clients or devices.
--
-- The engine refuses documents over 16 KiB as it serialises them; the
-- column allows twice that, since jsonb's text form adds spaces.
--
-- The column lives on the existing tenant table, so its forced row-level
-- security and its policies stay as they are.
ALTER TABLE field_definitions
    ADD COLUMN plugin_settings jsonb
        CHECK (plugin_settings IS NULL OR (jsonb_typeof(plugin_settings) = 'object'
            AND octet_length(plugin_settings::text) <= 32768));
