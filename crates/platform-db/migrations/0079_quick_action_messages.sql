-- The message a quick action prepares for the member to send from their
-- own phone once it has run (ADR 0041 §9): the phone fields it is sent to,
-- the plugin's starting templates by language and the workspace's own
-- text, as one JSON object. quick_actions already carries tenant_id with
-- forced row-level security; the new column changes neither. No message a
-- member prepares or sends is stored anywhere.
ALTER TABLE quick_actions
    ADD COLUMN message jsonb
        CHECK (message IS NULL
               OR (jsonb_typeof(message) = 'object' AND pg_column_size(message) <= 65536));
