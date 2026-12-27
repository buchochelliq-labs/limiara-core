-- Whether an iPhone may look up where the addresses saved in records are
-- (ADR 0046 §4.4). A decision of its own: address_lookup_ios is about what
-- a member types in the address box, and a yes to that was never one to
-- this. Null is undecided, and nothing saved is sent then.
ALTER TABLE workspace_settings
    ADD COLUMN address_lookup_saved_ios boolean;
