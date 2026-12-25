# Wasm plugin contract

**You cannot run a WebAssembly plugin yet.** The contract
(`plugins/hello-wasm/wit/hello.wit`) and an example component exist.
`apps/plugin-runner` proves that a plugin is refused files, environment
variables and network addresses it was not given. It does not load or run a
component.

The rule that stays: a plugin gets nothing unless it is granted. Files, the
environment, the database, secrets and the network are all closed, and any
future opening goes through a named capability.

To build a plugin today, start with
[Declaring objects](objects.md) or [Native plugins](native-plugin.md).
