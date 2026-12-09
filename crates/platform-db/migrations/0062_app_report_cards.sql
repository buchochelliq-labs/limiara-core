-- Reports administrators add to an app's Today home (ADR 0041 §5). A row
-- says which saved report appears on which app, and where; it grants
-- nothing. Each member sees the card only while the report is shared with
-- the workspace and its query plans for them, and its rows are run as
-- them, so the table holds placement only, never results.
CREATE TABLE app_report_cards (
    tenant_id uuid NOT NULL,
    app_id text NOT NULL CHECK (char_length(app_id) BETWEEN 1 AND 200),
    report_id uuid NOT NULL,
    position integer NOT NULL CHECK (position >= 0),
    added_at timestamptz NOT NULL,
    added_by uuid,
    PRIMARY KEY (tenant_id, app_id, report_id),
    FOREIGN KEY (tenant_id, report_id) REFERENCES reports (tenant_id, id) ON DELETE CASCADE
);
-- Deleting a report takes it off every app.
CREATE INDEX app_report_cards_report_idx ON app_report_cards (tenant_id, report_id);

ALTER TABLE app_report_cards ENABLE ROW LEVEL SECURITY;
ALTER TABLE app_report_cards FORCE ROW LEVEL SECURITY;
CREATE POLICY app_report_cards_tenant_isolation ON app_report_cards TO platform_app
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid)
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid);
CREATE POLICY app_report_cards_migrator_management ON app_report_cards TO platform_migrator
    USING (true) WITH CHECK (true);
