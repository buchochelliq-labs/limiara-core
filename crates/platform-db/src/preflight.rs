//! Checks a restored PostgreSQL server before it serves traffic, and the
//! manifest recorded beside each backup (#338).
//!
//! The preflight check runs as the application role, the one the API
//! connects as, and only reads: the catalog, the migration ledger, and
//! whether a tenant table shows a row to a session with no workspace or
//! with a workspace that does not exist. Its findings name roles, tables
//! and migrations, never credentials or tenant data.

use crate::CORE_MIGRATION_SENTINEL;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{PgPool, Row};
use uuid::Uuid;

/// The role the API connects as; the preflight check must run as it.
pub const APPLICATION_ROLE: &str = "platform_app";
/// The roles a server needs: the migration owner and the two runtime roles.
pub const MIGRATION_ROLE: &str = "platform_migrator";
pub const RUNTIME_ROLES: [&str; 2] = [APPLICATION_ROLE, "platform_worker"];

/// Tables with a `tenant_id` column that a runtime role may reach without
/// row-level security, and why. The migration ledger is the platform's own:
/// every row carries the fixed all-zero tenant and none holds tenant data.
pub const TENANT_TABLES_WITHOUT_RLS: &[&str] = &["public.plugin_migration_ledger"];

/// The ledger's tenant for platform-wide rows.
const LEDGER_TENANT: Uuid = Uuid::nil();

/// One reason the server is not ready to take traffic.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Finding {
    /// Stable code, such as `preflight.rls_missing`.
    pub code: &'static str,
    /// What is wrong and what to do, naming no credential or tenant data.
    pub message: String,
}

impl Finding {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PreflightReport {
    pub backend: &'static str,
    /// The newest core migration the database has applied.
    pub schema: Option<String>,
    /// The newest core migration this binary knows.
    pub binary_schema: &'static str,
    /// How many tenant tables were checked for row-level security.
    pub tenant_tables: usize,
    pub findings: Vec<Finding>,
}

impl PreflightReport {
    pub fn passed(&self) -> bool {
        self.findings.is_empty()
    }
}

/// Checks the server the pool reaches. An `Err` means the database could
/// not be read at all; every other problem is a finding.
pub async fn preflight(pool: &PgPool) -> Result<PreflightReport, sqlx::Error> {
    let mut findings = Vec::new();

    let session = sqlx::query(
        "SELECT current_user::text, session_user::text, \
                (SELECT rolsuper OR rolbypassrls FROM pg_catalog.pg_roles WHERE rolname = current_user) \
         FROM (SELECT 1) AS one",
    )
    .fetch_one(pool)
    .await?;
    let current: String = session.try_get(0)?;
    let session_user: String = session.try_get(1)?;
    let privileged: Option<bool> = session.try_get(2)?;
    let as_application = current == APPLICATION_ROLE
        && session_user == APPLICATION_ROLE
        && privileged == Some(false);
    if !as_application {
        findings.push(Finding::new(
            "preflight.wrong_role",
            format!(
                "the check connected as {current}; run it with the API's own database URL, \
                 which connects as {APPLICATION_ROLE}, so tenant isolation is checked as the API sees it"
            ),
        ));
    }

    let schema = schema_findings(pool, &mut findings).await?;
    role_findings(pool, &mut findings).await?;
    let tables = tenant_tables(pool).await?;
    for table in &tables {
        if !table.forced_rls {
            findings.push(Finding::new(
                "preflight.rls_missing",
                format!(
                    "{} has a tenant_id column but row-level security is not enabled and forced; \
                     restore its policies from the migrations before serving traffic",
                    table.name
                ),
            ));
        }
        if let Some(owner) = &table.runtime_owner {
            findings.push(Finding::new(
                "preflight.runtime_role_owns_table",
                format!(
                    "{} is owned by {owner}; tables must be owned by {MIGRATION_ROLE}",
                    table.name
                ),
            ));
        }
    }
    if as_application {
        isolation_findings(pool, &tables, &mut findings).await?;
    }

    Ok(PreflightReport {
        backend: "postgres",
        schema,
        binary_schema: CORE_MIGRATION_SENTINEL,
        tenant_tables: tables.len(),
        findings,
    })
}

async fn newest_core_migration(pool: &PgPool) -> Result<Option<String>, sqlx::Error> {
    let ledger: bool = sqlx::query_scalar(
        "SELECT pg_catalog.to_regclass('public.plugin_migration_ledger') IS NOT NULL",
    )
    .fetch_one(pool)
    .await?;
    if !ledger {
        return Ok(None);
    }
    sqlx::query_scalar(
        "SELECT max(migration_id) FROM public.plugin_migration_ledger \
         WHERE tenant_id = $1 AND plugin_id = 'platform.core'",
    )
    .bind(LEDGER_TENANT)
    .fetch_one(pool)
    .await
}

async fn schema_findings(
    pool: &PgPool,
    findings: &mut Vec<Finding>,
) -> Result<Option<String>, sqlx::Error> {
    let newest = newest_core_migration(pool).await?;
    match &newest {
        None => findings.push(Finding::new(
            "preflight.schema_missing",
            "the database holds no platform migrations; restore the backup, or run migrations for a new server",
        )),
        Some(newest) => {
            if let Some(finding) = compare_schema(newest) {
                findings.push(finding);
            }
        }
    }
    Ok(newest)
}

/// Compares the newest core migration a database (or a backup) holds with
/// the newest this binary knows. Migration ids sort in the order they run.
pub fn compare_schema(newest: &str) -> Option<Finding> {
    if newest > CORE_MIGRATION_SENTINEL {
        Some(Finding::new(
            "preflight.schema_newer",
            format!(
                "the database is at migration {newest}, newer than this binary's {CORE_MIGRATION_SENTINEL}; \
                 run a binary at least as new as the one that made the backup"
            ),
        ))
    } else if newest < CORE_MIGRATION_SENTINEL {
        Some(Finding::new(
            "preflight.schema_older",
            format!(
                "the database is at migration {newest}, older than this binary's {CORE_MIGRATION_SENTINEL}; \
                 run the migrations before serving traffic"
            ),
        ))
    } else {
        None
    }
}

async fn role_findings(pool: &PgPool, findings: &mut Vec<Finding>) -> Result<(), sqlx::Error> {
    for role in std::iter::once(MIGRATION_ROLE).chain(RUNTIME_ROLES) {
        let row = sqlx::query(
            "SELECT rolsuper, rolbypassrls, rolcanlogin FROM pg_catalog.pg_roles WHERE rolname = $1",
        )
        .bind(role)
        .fetch_optional(pool)
        .await?;
        let Some(row) = row else {
            findings.push(Finding::new(
                "preflight.role_missing",
                format!(
                    "the role {role} does not exist; run the role provisioning (provision-db-roles) on this server"
                ),
            ));
            continue;
        };
        let superuser: bool = row.try_get(0)?;
        let bypasses_rls: bool = row.try_get(1)?;
        let can_login: bool = row.try_get(2)?;
        if superuser || bypasses_rls {
            findings.push(Finding::new(
                "preflight.role_privileged",
                format!(
                    "the role {role} is a superuser or bypasses row-level security; \
                     run the role provisioning, which makes it NOSUPERUSER NOBYPASSRLS"
                ),
            ));
        }
        if !can_login {
            findings.push(Finding::new(
                "preflight.role_cannot_log_in",
                format!("the role {role} cannot log in; run the role provisioning"),
            ));
        }
    }
    Ok(())
}

struct TenantTable {
    /// Schema-qualified, as `schema.table`.
    name: String,
    forced_rls: bool,
    runtime_owner: Option<String>,
    /// The application role may read it, so isolation is probed.
    readable: bool,
    /// The statement that asks whether it shows any row.
    probe: String,
}

/// Every table with a `tenant_id` column that a runtime role can reach,
/// apart from [`TENANT_TABLES_WITHOUT_RLS`].
async fn tenant_tables(pool: &PgPool) -> Result<Vec<TenantTable>, sqlx::Error> {
    let rows = sqlx::query(
        r#"
        SELECT namespace.nspname || '.' || relation.relname,
               relation.relrowsecurity AND relation.relforcerowsecurity,
               CASE WHEN owner.rolname = ANY ($1) THEN owner.rolname::text END,
               pg_catalog.has_table_privilege($2, relation.oid, 'SELECT'),
               pg_catalog.format('SELECT EXISTS (SELECT 1 FROM %I.%I)', namespace.nspname, relation.relname)
        FROM pg_catalog.pg_class AS relation
        JOIN pg_catalog.pg_namespace AS namespace ON namespace.oid = relation.relnamespace
        JOIN pg_catalog.pg_roles AS owner ON owner.oid = relation.relowner
        JOIN pg_catalog.pg_attribute AS attribute
          ON attribute.attrelid = relation.oid
         AND attribute.attname = 'tenant_id'
         AND NOT attribute.attisdropped
        WHERE relation.relkind IN ('r', 'p')
          AND namespace.nspname NOT IN ('pg_catalog', 'information_schema')
          AND namespace.nspname NOT LIKE 'pg\_%'
          AND EXISTS (
            SELECT 1 FROM pg_catalog.pg_roles AS runtime
            WHERE runtime.rolname = ANY ($1)
              AND pg_catalog.has_table_privilege(
                    runtime.oid, relation.oid,
                    'SELECT, INSERT, UPDATE, DELETE, TRUNCATE, REFERENCES, TRIGGER')
          )
        ORDER BY 1
        "#,
    )
    .bind(&RUNTIME_ROLES[..])
    .bind(APPLICATION_ROLE)
    .fetch_all(pool)
    .await?;
    let mut tables = Vec::with_capacity(rows.len());
    for row in rows {
        let name: String = row.try_get(0)?;
        if TENANT_TABLES_WITHOUT_RLS.contains(&name.as_str()) {
            continue;
        }
        tables.push(TenantTable {
            name,
            forced_rls: row.try_get(1)?,
            runtime_owner: row.try_get(2)?,
            readable: row.try_get(3)?,
            probe: row.try_get(4)?,
        });
    }
    Ok(tables)
}

/// Asks, in a read-only transaction, whether any tenant table shows a row
/// to a session with no workspace set, then to one whose workspace is a
/// fresh id no tenant has. Both must see nothing. Only whether a row is
/// visible is read, never a row.
async fn isolation_findings(
    pool: &PgPool,
    tables: &[TenantTable],
    findings: &mut Vec<Finding>,
) -> Result<(), sqlx::Error> {
    let unknown = Uuid::now_v7().to_string();
    for (label, tenant) in [
        ("no workspace", ""),
        ("an unknown workspace", unknown.as_str()),
    ] {
        let mut transaction = pool.begin().await?;
        sqlx::query("SET TRANSACTION READ ONLY")
            .execute(&mut *transaction)
            .await?;
        sqlx::query("SELECT pg_catalog.set_config('statement_timeout', '10s', true)")
            .execute(&mut *transaction)
            .await?;
        sqlx::query("SELECT pg_catalog.set_config('app.tenant_id', $1, true)")
            .bind(tenant)
            .execute(&mut *transaction)
            .await?;
        for table in tables.iter().filter(|table| table.readable) {
            let visible: bool = sqlx::query_scalar(&table.probe)
                .fetch_one(&mut *transaction)
                .await?;
            if visible {
                findings.push(Finding::new(
                    "preflight.isolation_failed",
                    format!(
                        "{} shows rows to {APPLICATION_ROLE} with {label}; \
                         its row-level security policies are missing or wrong",
                        table.name
                    ),
                ));
            }
        }
        transaction.rollback().await?;
    }
    Ok(())
}

/// Recorded beside each backup, so a restore onto a mismatched install is
/// refused before anything is changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupManifest {
    pub format: u32,
    pub backend: String,
    /// The newest core migration the backed-up database had applied.
    pub schema: String,
    /// The version of the binary that wrote the manifest.
    pub binary_version: String,
    pub created_at: DateTime<Utc>,
}

pub const BACKUP_MANIFEST_FORMAT: u32 = 1;

/// The manifest for the database the pool reaches, as `binary_version`
/// writes it.
pub async fn backup_manifest(
    pool: &PgPool,
    binary_version: &str,
) -> Result<Option<BackupManifest>, sqlx::Error> {
    Ok(newest_core_migration(pool)
        .await?
        .map(|schema| BackupManifest {
            format: BACKUP_MANIFEST_FORMAT,
            backend: "postgres".to_owned(),
            schema,
            binary_version: binary_version.to_owned(),
            created_at: Utc::now(),
        }))
}

/// Why a backup cannot be restored with this binary onto `backend`.
pub fn check_restore(manifest: &BackupManifest, backend: &str) -> Vec<Finding> {
    let mut findings = Vec::new();
    if manifest.format != BACKUP_MANIFEST_FORMAT {
        findings.push(Finding::new(
            "restore.unknown_format",
            format!(
                "the manifest is format {}, which this binary does not read; use the binary that made the backup",
                manifest.format
            ),
        ));
        return findings;
    }
    if manifest.backend != backend {
        findings.push(Finding::new(
            "restore.backend_mismatch",
            format!(
                "the backup is of a {} server and this install is configured for {backend}",
                manifest.backend
            ),
        ));
    }
    if manifest.schema.as_str() > CORE_MIGRATION_SENTINEL {
        findings.push(Finding::new(
            "restore.schema_newer",
            format!(
                "the backup is at migration {}, newer than this binary's {CORE_MIGRATION_SENTINEL}; \
                 install version {} or later before restoring",
                manifest.schema, manifest.binary_version
            ),
        ));
    }
    findings
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(schema: &str) -> BackupManifest {
        BackupManifest {
            format: BACKUP_MANIFEST_FORMAT,
            backend: "postgres".to_owned(),
            schema: schema.to_owned(),
            binary_version: "9.9.9".to_owned(),
            created_at: Utc::now(),
        }
    }

    #[test]
    fn a_backup_from_this_schema_or_an_older_one_restores() {
        assert!(check_restore(&manifest(CORE_MIGRATION_SENTINEL), "postgres").is_empty());
        assert!(check_restore(&manifest("0001_core.sql"), "postgres").is_empty());
    }

    #[test]
    fn a_backup_from_a_newer_schema_is_refused_before_anything_changes() {
        let findings = check_restore(&manifest("9999_future.sql"), "postgres");
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].code, "restore.schema_newer");
        assert!(findings[0].message.contains("9.9.9"));
    }

    #[test]
    fn a_backup_of_another_backend_is_refused() {
        let findings = check_restore(&manifest(CORE_MIGRATION_SENTINEL), "sqlite");
        assert_eq!(findings[0].code, "restore.backend_mismatch");
    }

    #[test]
    fn a_manifest_in_an_unknown_format_is_refused_alone() {
        let mut unknown = manifest("9999_future.sql");
        unknown.format = 2;
        let findings = check_restore(&unknown, "sqlite");
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].code, "restore.unknown_format");
    }

    #[test]
    fn the_schema_is_compared_with_the_binarys() {
        assert_eq!(compare_schema(CORE_MIGRATION_SENTINEL), None);
        assert_eq!(
            compare_schema("9999_future.sql").map(|finding| finding.code),
            Some("preflight.schema_newer")
        );
        assert_eq!(
            compare_schema("0001_core.sql").map(|finding| finding.code),
            Some("preflight.schema_older")
        );
    }
}
