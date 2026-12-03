#![forbid(unsafe_code)]

pub mod automation_jobs;
pub mod bulk_jobs;
pub mod device_notifications;
pub mod draft_keys;
pub mod extension_retention;
pub mod outbox_publisher;
pub mod plugin_runtime;
pub mod recycle_bin;

use plugin_runtime_native::{NativeExtensionHost, NativeWorkerPlugin};
use std::sync::Arc;

/// What links the worker's native plugins, given the tenant pool.
pub type LinkWorkerPlugins =
    fn(&sqlx::PgPool) -> Result<Vec<Arc<dyn NativeWorkerPlugin>>, plugin_contract::ManifestError>;

/// Trusted native plugins linked into this worker binary. Each must declare
/// every consumer and job it implements in its manifest; a manifest that does
/// not parse stops startup rather than silently dropping background work.
/// `tenant_pool` reaches the object engine in each tenant's own context,
/// through which plugins read, and only read, the engine's fields.
pub fn linked_worker_plugins(
    tenant_pool: &sqlx::PgPool,
) -> Result<Vec<Arc<dyn NativeWorkerPlugin>>, plugin_contract::ManifestError> {
    // Plugins read the engine's fields; they never get the store, whose
    // transactions act as the engine.
    let objects: Arc<dyn platform_objects::ObjectStore> = Arc::new(
        platform_objects::store::PostgresObjectStore::new(tenant_pool.clone()),
    );
    let fields = Arc::new(platform_objects::store::StoreFieldReader::new(objects));
    Ok(vec![Arc::new(
        contacts_plugin::worker::ContactsWorkerPlugin::new(fields)?,
    )])
}

/// Record hosts linked into this worker that can purge extension values of
/// removed plugins. Each runs its own statements in its execution context.
pub fn linked_extension_hosts(tenant_pool: &sqlx::PgPool) -> Vec<Arc<dyn NativeExtensionHost>> {
    vec![Arc::new(
        contacts_plugin::extension_host::ContactsExtensionHost::new(tenant_pool.clone()),
    )]
}
