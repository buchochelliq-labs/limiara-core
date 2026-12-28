//! Tests alone: what Sales and Field Service, two of the plugins the apps
//! carry, ask of the object engine, on SQLite and on PostgreSQL. They are
//! apart from the engine's own suite in `platform-objects`, which installs
//! neither: it is tried on a sample plugin of its own,
//! `fixtures/plugins/deliveries`. Beside them, what the packages the apps
//! carry declare, in `tests/manifests.rs`, and what the engine and the apps must
//! agree on, in `tests/apps.rs`.

#![forbid(unsafe_code)]
