-- Saves to the phone's Contacts the workspace has taken (ADR 0052 §4): each
-- save's id, per member, so a save a device sends again after a lost answer
-- is audited once, and when it arrived, so the engine can limit how many a
-- member sends. No record, no value: the audit entry names the record.
CREATE TABLE device_contacts_exports (
    tenant_id uuid NOT NULL REFERENCES tenants(id),
    user_id uuid NOT NULL,
    id uuid NOT NULL,
    received_at timestamptz NOT NULL,
    PRIMARY KEY (tenant_id, user_id, id)
);

CREATE INDEX device_contacts_exports_member
    ON device_contacts_exports (tenant_id, user_id, received_at);

ALTER TABLE device_contacts_exports ENABLE ROW LEVEL SECURITY;
ALTER TABLE device_contacts_exports FORCE ROW LEVEL SECURITY;
CREATE POLICY device_contacts_exports_tenant_isolation ON device_contacts_exports TO platform_app
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid)
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid);
CREATE POLICY device_contacts_exports_migrator_management ON device_contacts_exports TO platform_migrator
    USING (true) WITH CHECK (true);
