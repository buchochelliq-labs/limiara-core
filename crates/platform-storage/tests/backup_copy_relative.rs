//! A backup copy to a bare file name, which lands in the current directory.
//! In its own test binary, since it changes the process's current
//! directory. Run with `--features encryption`.
#![cfg(feature = "encryption")]

use platform_storage::keys::{DatabaseKey, MemoryKeys};
use platform_storage::sqlite::{SqliteTenantDatabases, TenantMigration};
use std::sync::Arc;
use uuid::Uuid;

const NOTES: TenantMigration = TenantMigration {
    owner: "test.notes",
    id: "0001_notes",
    sql: "CREATE TABLE notes (tenant_id TEXT NOT NULL, body TEXT NOT NULL)",
};

/// A bare file name has an empty parent: the copy is made, and the
/// directory flush uses the current directory rather than failing.
#[tokio::test]
async fn a_copy_to_a_bare_file_name_is_made() {
    let directory = tempfile::tempdir().expect("dir");
    let source = SqliteTenantDatabases::new(directory.path().join("live"), &[NOTES])
        .with_keys(Arc::new(MemoryKeys::new()));
    let tenant = Uuid::now_v7();
    let mut tx = source.begin(tenant).await.expect("transaction");
    sqlx::query("INSERT INTO notes (tenant_id, body) VALUES (?1, 'kept')")
        .bind(tenant.to_string())
        .execute(&mut *tx)
        .await
        .expect("insert");
    tx.commit().await.expect("commit");
    std::env::set_current_dir(directory.path()).expect("current directory");
    source
        .export_copy(
            tenant,
            std::path::Path::new("backup.sqlite"),
            &DatabaseKey::generate(),
            r#"{"workspace":"Harbour"}"#,
        )
        .await
        .expect("exported");
    assert!(directory.path().join("backup.sqlite").is_file());
    assert!(!directory.path().join(".backup.sqlite.partial").exists());
    source.close_all().await;
}
