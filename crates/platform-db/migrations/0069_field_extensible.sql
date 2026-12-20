-- A plugin's picklist to which the workspace may add its own values
-- (ADR 0045 E7). Which values are the workspace's is kept in the options.
ALTER TABLE field_definitions ADD COLUMN extensible boolean NOT NULL DEFAULT false;
