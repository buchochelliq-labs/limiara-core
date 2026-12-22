-- Device pins (ADR 0041 §8, "Always on the device"): the records of a
-- plugin object that a synced device always keeps in full, as the plugin's
-- manifest declares them. Only a plugin's installation sets it, after the
-- engine checked its cap and that its filter bounds what it keeps.
ALTER TABLE object_definitions
    ADD COLUMN device_pin jsonb
        CHECK (device_pin IS NULL OR (jsonb_typeof(device_pin) = 'object'
                                      AND octet_length(device_pin::text) <= 4096));
