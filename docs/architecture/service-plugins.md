# External service plugins

An external service plugin would run as its own program, in any language, and
talk to Limiara over a protocol.

**This is not usable yet.** `proto/plugin/v1/plugin.proto` defines the first
version of the protocol: greeting, health, checking its configuration, receiving
events and stopping cleanly. Nothing starts or supervises such a plugin.

Before one can run, these are needed: an identity for each plugin, encrypted
connections with both sides checked, approved capabilities, network isolation,
resource limits, and secrets handed out by the platform.

To connect another system today, use an
[API client](../api/objects.md#api-clients).
