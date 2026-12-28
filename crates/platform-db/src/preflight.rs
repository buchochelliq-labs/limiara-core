//! Checks a restored PostgreSQL server before it serves traffic, and the
//! manifest recorded beside each backup (#338).
//!
//! The preflight check runs as the application role, the one the API
//! connects as, and only reads: the catalog, the migration ledger, the
//! workspace and plugin ids, and whether a tenant table shows a row from
//! another workspace than the one a session is set to. Its findings name
//! roles, tables and migrations, never credentials or tenant data.

use crate::CORE_MIGRATION_SENTINEL;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{PgPool, Postgres, Row, Transaction};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

/// The role the API connects as; the preflight check must run as it.
pub const APPLICATION_ROLE: &str = "platform_app";
/// The roles a server needs: the migration owner and the two runtime roles.
pub const MIGRATION_ROLE: &str = "platform_migrator";
pub const RUNTIME_ROLES: [&str; 2] = [APPLICATION_ROLE, "platform_worker"];

/// The platform-wide tables a runtime role may reach without row-level
/// security. Each holds no workspace's data, or reaches it only through
/// the platform's own checks: accounts, sessions and sign-in state, the
/// workspace list, the plugin catalogue, and the migration ledger (whose
/// rows all carry the fixed all-zero tenant). Any other relation a
/// runtime role can reach must be a table with row-level security
/// enabled and forced.
pub const PLATFORM_WIDE_TABLES: &[&str] = &[
    "public.device_authorizations",
    "public.draft_keys",
    "public.external_identities",
    "public.id_prefix_registry",
    "public.oidc_login_transactions",
    "public.permissions",
    "public.plugin_catalogue",
    "public.plugin_migration_ledger",
    "public.plugin_versions",
    "public.sessions",
    "public.tenants",
    "public.users",
];

/// How many workspaces the isolation probe sets a session to. Each is
/// asked whether it sees another workspace's rows; past this many, the
/// rest are not probed, and the report says how many were.
pub const PROBED_TENANTS: i64 = 50;

/// The ledger's tenant for platform-wide rows.
const LEDGER_TENANT: Uuid = Uuid::nil();

/// The temporary role `infra/postgres/restore-backup.sh` loads a backup
/// as. The script drops it when it ends; one still there means a restore
/// did not finish, and it can log in and bypass row-level security.
pub const RESTORE_ROLE: &str = "platform_restore";

/// The extension guard's event triggers, from role provisioning.
const GUARD_TRIGGERS: [&str; 2] = [
    "platform_refuse_extension_changes",
    "platform_refuse_extension_drops",
];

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
    /// How many relations a runtime role can reach.
    pub relations: usize,
    /// How many of them have a `tenant_id` column and were probed.
    pub tenant_tables: usize,
    /// How many workspaces the isolation probe set a session to.
    pub tenants_probed: usize,
    /// Roles that are superusers or bypass row-level security. Only the
    /// bootstrap role should be: compare with the roles you provisioned.
    pub privileged_roles: Vec<String>,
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
    let privileged_roles = privileged_roles(pool).await?;
    definer_findings(pool, &mut findings).await?;
    guard_findings(pool, &mut findings).await?;
    let relations = reachable_relations(pool).await?;
    for relation in &relations {
        relation_findings(relation, &mut findings);
    }
    let tenant_tables: Vec<&Relation> = relations
        .iter()
        .filter(|relation| relation.probe.is_some())
        .collect();
    let mut tenants_probed = 0;
    if as_application {
        tenants_probed = isolation_findings(pool, &tenant_tables, &mut findings).await?;
    }

    Ok(PreflightReport {
        backend: "postgres",
        schema,
        binary_schema: CORE_MIGRATION_SENTINEL,
        relations: relations.len(),
        tenant_tables: tenant_tables.len(),
        tenants_probed,
        privileged_roles,
        findings,
    })
}

/// The number a core migration id starts with, when it has the shape the
/// platform gives them: four digits, an underscore, a name of lowercase
/// letters, digits and underscores, `.sql`.
pub fn migration_number(id: &str) -> Option<u32> {
    let name = id.strip_suffix(".sql")?;
    let (number, rest) = name.split_at_checked(4)?;
    let rest = rest.strip_prefix('_')?;
    if !number.bytes().all(|byte| byte.is_ascii_digit())
        || rest.is_empty()
        || !rest
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
    {
        return None;
    }
    number.parse().ok()
}

/// The core migrations the ledger records: the newest, and how many there
/// are. `None` when the database has no ledger or no core migration.
async fn core_migrations(pool: &PgPool) -> Result<Option<(String, i64)>, sqlx::Error> {
    let ledger: bool = sqlx::query_scalar(
        "SELECT pg_catalog.to_regclass('public.plugin_migration_ledger') IS NOT NULL",
    )
    .fetch_one(pool)
    .await?;
    if !ledger {
        return Ok(None);
    }
    let rows: Vec<String> = sqlx::query_scalar(
        "SELECT migration_id FROM public.plugin_migration_ledger \
         WHERE tenant_id = $1 AND plugin_id = 'platform.core'",
    )
    .bind(LEDGER_TENANT)
    .fetch_all(pool)
    .await?;
    let count = i64::try_from(rows.len()).unwrap_or(i64::MAX);
    // The newest by number. An id of another shape sorts after every
    // numbered one, so it is the one reported, not hidden.
    Ok(rows
        .into_iter()
        .max_by_key(|id| {
            (
                migration_number(id).map_or(1, |_| 0),
                migration_number(id),
                id.clone(),
            )
        })
        .map(|newest| (newest, count)))
}

async fn schema_findings(
    pool: &PgPool,
    findings: &mut Vec<Finding>,
) -> Result<Option<String>, sqlx::Error> {
    let migrations = core_migrations(pool).await?;
    match &migrations {
        None => findings.push(Finding::new(
            "preflight.schema_missing",
            "the database holds no platform migrations; restore the backup, or run migrations for a new server",
        )),
        Some((newest, count)) => {
            if let Some(finding) = compare_schema(newest) {
                findings.push(finding);
            }
            // Core migrations are numbered from 0001 without gaps, so the
            // ledger holds as many as the newest one's number.
            if let Some(number) = migration_number(newest) {
                if i64::from(number) != *count {
                    findings.push(Finding::new(
                        "preflight.schema_gap",
                        format!(
                            "the ledger records {count} core migrations up to {newest}; \
                             some are missing or unknown, so the restore is incomplete"
                        ),
                    ));
                }
            }
        }
    }
    Ok(migrations.map(|(newest, _)| newest))
}

/// Compares the newest core migration a database (or a backup) holds with
/// the newest this binary knows, by number.
pub fn compare_schema(newest: &str) -> Option<Finding> {
    let Some(number) = migration_number(newest) else {
        return Some(Finding::new(
            "preflight.schema_unknown",
            "the newest core migration recorded is not a platform migration id; \
             the ledger is damaged or not this platform's",
        ));
    };
    let binary = migration_number(CORE_MIGRATION_SENTINEL).unwrap_or(u32::MAX);
    if number > binary {
        Some(Finding::new(
            "preflight.schema_newer",
            format!(
                "the database is at migration {newest}, newer than this binary's {CORE_MIGRATION_SENTINEL}; \
                 run a binary at least as new as the one that made the backup"
            ),
        ))
    } else if number < binary {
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
    let platform_roles: Vec<&str> = std::iter::once(MIGRATION_ROLE)
        .chain(RUNTIME_ROLES)
        .collect();
    for role in &platform_roles {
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
    // A platform role that is a member of another role can act with its
    // rights, a superuser's among them; provisioning grants none.
    let memberships: Vec<(String, String)> = sqlx::query_as(
        "SELECT member.rolname::text, granted.rolname::text \
         FROM pg_catalog.pg_auth_members AS membership \
         JOIN pg_catalog.pg_roles AS member ON member.oid = membership.member \
         JOIN pg_catalog.pg_roles AS granted ON granted.oid = membership.roleid \
         WHERE member.rolname = ANY ($1) ORDER BY 1, 2",
    )
    .bind(&platform_roles)
    .fetch_all(pool)
    .await?;
    let restore_role_left: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM pg_catalog.pg_roles WHERE rolname = $1)")
            .bind(RESTORE_ROLE)
            .fetch_one(pool)
            .await?;
    if restore_role_left {
        findings.push(Finding::new(
            "preflight.restore_role_left",
            format!(
                "the role {RESTORE_ROLE} is still there: a restore did not finish, and it can log in and \
                 bypass row-level security; drop the database, provision a new one and restore again"
            ),
        ));
    }
    for (member, granted) in memberships {
        findings.push(Finding::new(
            "preflight.role_member",
            format!(
                "{member} is a member of {granted} and can act with its rights; \
                 revoke it (REVOKE {granted} FROM {member}) before serving traffic"
            ),
        ));
    }
    Ok(())
}

async fn privileged_roles(pool: &PgPool) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT rolname::text FROM pg_catalog.pg_roles \
         WHERE (rolsuper OR rolbypassrls) AND rolname NOT LIKE 'pg\\_%' ORDER BY 1",
    )
    .fetch_all(pool)
    .await
}

/// A function that runs with its owner's rights, which a runtime role can
/// call, must not be owned by a role that is a superuser or bypasses
/// row-level security: calling it would hand those rights on.
async fn definer_findings(pool: &PgPool, findings: &mut Vec<Finding>) -> Result<(), sqlx::Error> {
    let rows: Vec<(String, String)> = sqlx::query_as(
        r#"
        SELECT function.oid::regprocedure::text, owner.rolname::text
        FROM pg_catalog.pg_proc AS function
        JOIN pg_catalog.pg_namespace AS namespace ON namespace.oid = function.pronamespace
        JOIN pg_catalog.pg_roles AS owner ON owner.oid = function.proowner
        WHERE function.prosecdef
          AND (owner.rolsuper OR owner.rolbypassrls)
          AND namespace.nspname NOT IN ('pg_catalog', 'information_schema')
          AND namespace.nspname NOT LIKE 'pg\_%'
          AND EXISTS (
            SELECT 1 FROM pg_catalog.pg_roles AS runtime
            WHERE runtime.rolname = ANY ($1)
              AND pg_catalog.has_function_privilege(runtime.oid, function.oid, 'EXECUTE')
          )
        ORDER BY 1
        "#,
    )
    .bind(&RUNTIME_ROLES[..])
    .fetch_all(pool)
    .await?;
    for (function, owner) in rows {
        findings.push(Finding::new(
            "preflight.definer_privileged",
            format!(
                "{function} runs as {owner}, which is a superuser or bypasses row-level security, \
                 and a runtime role can call it; drop it or give it to {MIGRATION_ROLE}"
            ),
        ));
    }
    Ok(())
}

/// Role provisioning installs a guard that refuses extension changes from
/// anyone but a superuser. Where it is installed, both event triggers must
/// be enabled, and they and their function owned by a superuser.
async fn guard_findings(pool: &PgPool, findings: &mut Vec<Finding>) -> Result<(), sqlx::Error> {
    let installed: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM pg_catalog.pg_namespace WHERE nspname = 'platform_guard')",
    )
    .fetch_one(pool)
    .await?;
    if !installed {
        return Ok(());
    }
    let rows: Vec<(String, String, bool)> = sqlx::query_as(
        "SELECT trigger.evtname::text, trigger.evtenabled::text, \
                owner.rolsuper AND function_owner.rolsuper \
         FROM pg_catalog.pg_event_trigger AS trigger \
         JOIN pg_catalog.pg_roles AS owner ON owner.oid = trigger.evtowner \
         JOIN pg_catalog.pg_proc AS function ON function.oid = trigger.evtfoid \
         JOIN pg_catalog.pg_roles AS function_owner ON function_owner.oid = function.proowner \
         WHERE trigger.evtname = ANY ($1)",
    )
    .bind(&GUARD_TRIGGERS[..])
    .fetch_all(pool)
    .await?;
    for name in GUARD_TRIGGERS {
        let sound = rows.iter().any(|(found, enabled, owned)| {
            found == name && matches!(enabled.as_str(), "O" | "A") && *owned
        });
        if !sound {
            findings.push(Finding::new(
                "preflight.guard_missing",
                format!(
                    "the event trigger {name} is missing, disabled or not owned by a superuser; \
                     run the role provisioning, which installs it"
                ),
            ));
        }
    }
    Ok(())
}

/// A relation a runtime role can reach by any privilege.
struct Relation {
    /// Schema-qualified, as `schema.table`.
    name: String,
    /// `r` table, `p` partitioned table, `v` view, `m` materialized view,
    /// `f` foreign table.
    kind: String,
    forced_rls: bool,
    runtime_owner: Option<String>,
    /// For a table with a `tenant_id` column the application role can
    /// read, the statements the isolation probe runs.
    probe: Option<Probe>,
    /// The table's row-level security policies, as text, to find the
    /// plugin ids they compare `app.plugin_id` with: the probe tries each.
    policies: String,
}

struct Probe {
    /// Whether the session sees any row.
    any_row: String,
    /// Whether it sees a row of another workspace than `$1`, or of none.
    /// Range reads, so each is a short walk of the tenant-first index.
    other_tenant: String,
}

/// Every relation in the platform's schemas that a runtime role can reach
/// by any table or column privilege.
async fn reachable_relations(pool: &PgPool) -> Result<Vec<Relation>, sqlx::Error> {
    let rows = sqlx::query(
        r#"
        SELECT namespace.nspname || '.' || relation.relname,
               relation.relkind::text,
               relation.relrowsecurity AND relation.relforcerowsecurity,
               CASE WHEN owner.rolname = ANY ($1) THEN owner.rolname::text END,
               EXISTS (
                 SELECT 1 FROM pg_catalog.pg_attribute AS attribute
                 WHERE attribute.attrelid = relation.oid
                   AND attribute.attname = 'tenant_id'
                   AND NOT attribute.attisdropped
               )
               AND pg_catalog.has_schema_privilege($2, namespace.oid, 'USAGE')
               AND pg_catalog.has_column_privilege($2, relation.oid, 'tenant_id', 'SELECT'),
               pg_catalog.format('SELECT EXISTS (SELECT 1 FROM %I.%I)',
                                 namespace.nspname, relation.relname),
               pg_catalog.format(
                 'SELECT EXISTS (SELECT 1 FROM %1$I.%2$I WHERE tenant_id < $1) '
                 'OR EXISTS (SELECT 1 FROM %1$I.%2$I WHERE tenant_id > $1) '
                 'OR EXISTS (SELECT 1 FROM %1$I.%2$I WHERE tenant_id IS NULL)',
                 namespace.nspname, relation.relname),
               coalesce((
                 SELECT pg_catalog.string_agg(
                          coalesce(pg_catalog.pg_get_expr(policy.polqual, policy.polrelid), '') || ' ' ||
                          coalesce(pg_catalog.pg_get_expr(policy.polwithcheck, policy.polrelid), ''), ' ')
                 FROM pg_catalog.pg_policy AS policy WHERE policy.polrelid = relation.oid
               ), '')
        FROM pg_catalog.pg_class AS relation
        JOIN pg_catalog.pg_namespace AS namespace ON namespace.oid = relation.relnamespace
        JOIN pg_catalog.pg_roles AS owner ON owner.oid = relation.relowner
        WHERE relation.relkind IN ('r', 'p', 'v', 'm', 'f')
          AND namespace.nspname NOT IN ('pg_catalog', 'information_schema')
          AND namespace.nspname NOT LIKE 'pg\_%'
          AND EXISTS (
            SELECT 1 FROM pg_catalog.pg_roles AS runtime
            WHERE runtime.rolname = ANY ($1)
              AND (pg_catalog.has_table_privilege(
                     runtime.oid, relation.oid,
                     'SELECT, INSERT, UPDATE, DELETE, TRUNCATE, REFERENCES, TRIGGER')
                   OR pg_catalog.has_any_column_privilege(
                     runtime.oid, relation.oid, 'SELECT, INSERT, UPDATE, REFERENCES'))
          )
        ORDER BY 1
        "#,
    )
    .bind(&RUNTIME_ROLES[..])
    .bind(APPLICATION_ROLE)
    .fetch_all(pool)
    .await?;
    let mut relations = Vec::with_capacity(rows.len());
    for row in rows {
        let name: String = row.try_get(0)?;
        let kind: String = row.try_get(1)?;
        let probed: bool = row.try_get(4)?;
        let platform_wide = PLATFORM_WIDE_TABLES.contains(&name.as_str());
        let probe = if probed && !platform_wide && matches!(kind.as_str(), "r" | "p") {
            Some(Probe {
                any_row: row.try_get(5)?,
                other_tenant: row.try_get(6)?,
            })
        } else {
            None
        };
        relations.push(Relation {
            forced_rls: row.try_get(2)?,
            runtime_owner: row.try_get(3)?,
            policies: row.try_get(7)?,
            probe,
            name,
            kind,
        });
    }
    Ok(relations)
}

fn relation_findings(relation: &Relation, findings: &mut Vec<Finding>) {
    let name = &relation.name;
    let table = matches!(relation.kind.as_str(), "r" | "p");
    if !table {
        findings.push(Finding::new(
            "preflight.unexpected_relation",
            format!(
                "{name} is a view, materialized view or foreign table a runtime role can reach; \
                 the platform's schema has none, and row-level security does not cover them: \
                 drop it or revoke the runtime roles' privileges on it"
            ),
        ));
    } else if !PLATFORM_WIDE_TABLES.contains(&name.as_str()) && !relation.forced_rls {
        findings.push(Finding::new(
            "preflight.rls_missing",
            format!(
                "{name} is reachable by a runtime role but row-level security is not enabled and forced; \
                 restore its policies from the migrations before serving traffic"
            ),
        ));
    }
    if let Some(owner) = &relation.runtime_owner {
        findings.push(Finding::new(
            "preflight.runtime_role_owns_table",
            format!("{name} is owned by {owner}; tables must be owned by {MIGRATION_ROLE}"),
        ));
    }
}

/// Sets a session, in a read-only transaction, to each context the API
/// can be in, and asks each tenant table whether it shows a row it must
/// not: any row with no workspace, or with a workspace no tenant has; a
/// row of another workspace with a real one. Each context is tried with
/// no plugin and as each plugin whose id the table's policies name. Only
/// whether such a row exists is read, never a row. Answers how many real
/// workspaces were probed.
async fn isolation_findings(
    pool: &PgPool,
    tables: &[&Relation],
    findings: &mut Vec<Finding>,
) -> Result<usize, sqlx::Error> {
    let tenants: Vec<Uuid> = if readable(pool, "public.tenants").await? {
        // Row-level security on the workspace list would hide workspaces
        // from the probe, and a policy can leak only for a hidden one.
        let hidden: bool = sqlx::query_scalar(
            "SELECT relation.relrowsecurity \
                    OR EXISTS (SELECT 1 FROM pg_catalog.pg_policy AS policy \
                               WHERE policy.polrelid OPERATOR(pg_catalog.=) relation.oid) \
             FROM pg_catalog.pg_class AS relation \
             WHERE relation.oid OPERATOR(pg_catalog.=) 'public.tenants'::pg_catalog.regclass",
        )
        .fetch_one(pool)
        .await?;
        if hidden {
            findings.push(Finding::new(
                "preflight.tenants_hidden",
                "public.tenants has row-level security or policies, so the probe may not see \
                 every workspace; it has none on a provisioned server",
            ));
        }
        sqlx::query_scalar("SELECT id FROM public.tenants ORDER BY id LIMIT $1")
            .bind(PROBED_TENANTS)
            .fetch_all(pool)
            .await?
    } else {
        findings.push(Finding::new(
            "preflight.tenants_unreadable",
            format!(
                "{APPLICATION_ROLE} cannot read public.tenants, so no workspace of its own was probed; \
                 run the migrations and the role provisioning"
            ),
        ));
        Vec::new()
    };
    // For each table, the plugin contexts to try: none, and each plugin
    // id its policies name.
    let contexts: Vec<BTreeSet<String>> = tables
        .iter()
        .map(|table| {
            std::iter::once(String::new())
                .chain(plugin_ids_in(&table.policies))
                .collect()
        })
        .collect();
    let plugins: BTreeSet<&str> = contexts.iter().flatten().map(String::as_str).collect();

    let unknown = Uuid::now_v7();
    let mut workspaces: Vec<(Option<Uuid>, &str)> = vec![
        (None, "no workspace"),
        (Some(unknown), "an unknown workspace"),
    ];
    workspaces.extend(
        tenants
            .iter()
            .map(|tenant| (Some(*tenant), "a workspace of its own")),
    );
    // The first context each table leaked in, and the first error.
    let mut leaked: BTreeMap<usize, String> = BTreeMap::new();
    let mut failed: BTreeMap<usize, String> = BTreeMap::new();
    for (workspace, label) in workspaces {
        // With no workspace or an unknown one, a session must see no row;
        // with a real one, no other workspace's.
        let real = workspace.filter(|workspace| *workspace != unknown);
        for plugin in &plugins {
            let mut transaction = pool.begin().await?;
            sqlx::query("SET TRANSACTION READ ONLY")
                .execute(&mut *transaction)
                .await?;
            sqlx::query(
                "SELECT pg_catalog.set_config('statement_timeout', '10s', true), \
                        pg_catalog.set_config('app.tenant_id', $1, true), \
                        pg_catalog.set_config('app.plugin_id', $2, true)",
            )
            .bind(workspace.map(|id| id.to_string()).unwrap_or_default())
            .bind(*plugin)
            .execute(&mut *transaction)
            .await?;
            for (index, table) in tables.iter().enumerate() {
                if leaked.contains_key(&index) || !contexts[index].contains(*plugin) {
                    continue;
                }
                let Some(probe) = &table.probe else { continue };
                let answer = match real {
                    None => ask(&mut transaction, &probe.any_row, None).await?,
                    Some(tenant) => {
                        ask(&mut transaction, &probe.other_tenant, Some(tenant)).await?
                    }
                };
                match answer {
                    Ok(false) => {}
                    Ok(true) => {
                        let context = if plugin.is_empty() {
                            label.to_owned()
                        } else {
                            format!("{label}, as the plugin {plugin}")
                        };
                        leaked.insert(index, context);
                    }
                    Err(code) => {
                        failed.entry(index).or_insert(code);
                    }
                }
            }
            transaction.rollback().await?;
        }
    }
    for (index, context) in leaked {
        findings.push(Finding::new(
            "preflight.isolation_failed",
            format!(
                "{} shows {APPLICATION_ROLE} rows it must not with {context}; \
                 its row-level security policies are missing or wrong",
                tables[index].name
            ),
        ));
    }
    for (index, code) in failed {
        findings.push(Finding::new(
            "preflight.probe_failed",
            format!(
                "{} could not be probed for tenant isolation (database error {code}); \
                 check its privileges and policies",
                tables[index].name
            ),
        ));
    }
    Ok(tenants.len())
}

/// The plugin ids a table's policies name: each quoted literal, or element
/// of an array literal (`'{a.b,c.d}'`), shaped like one
/// (`platform.contacts`), other than the platform's own settings.
pub fn plugin_ids_in(policies: &str) -> BTreeSet<String> {
    string_literals(policies)
        .into_iter()
        .flat_map(|literal| {
            match literal
                .strip_prefix('{')
                .and_then(|inner| inner.strip_suffix('}'))
            {
                Some(elements) => elements
                    .split(',')
                    .map(|element| element.trim().trim_matches('"').to_owned())
                    .collect(),
                None => vec![literal],
            }
        })
        .filter(|literal| {
            !literal.starts_with("app.")
                && literal.contains('.')
                && literal.split('.').all(|part| {
                    !part.is_empty()
                        && part.bytes().all(|byte| {
                            byte.is_ascii_lowercase()
                                || byte.is_ascii_digit()
                                || byte == b'_'
                                || byte == b'-'
                        })
                })
        })
        .collect()
}

/// The string literals in SQL as PostgreSQL prints an expression: each
/// between single quotes, with a quote inside written twice. A quoted
/// identifier, between double quotes, is skipped whole, so a single quote
/// in a column's name does not start a literal.
fn string_literals(sql: &str) -> Vec<String> {
    let mut literals = Vec::new();
    let mut characters = sql.chars().peekable();
    while let Some(character) = characters.next() {
        if character == '"' {
            loop {
                match characters.next() {
                    Some('"') if characters.peek() == Some(&'"') => {
                        characters.next();
                    }
                    Some('"') | None => break,
                    Some(_) => {}
                }
            }
            continue;
        }
        if character != '\'' {
            continue;
        }
        let mut literal = String::new();
        loop {
            match characters.next() {
                Some('\'') if characters.peek() == Some(&'\'') => {
                    characters.next();
                    literal.push('\'');
                }
                Some('\'') | None => break,
                Some(other) => literal.push(other),
            }
        }
        literals.push(literal);
    }
    literals
}

/// Runs one probe under a savepoint, so a failure is the table's finding
/// and the other tables are still probed. `Err` holds the SQLSTATE.
async fn ask(
    transaction: &mut Transaction<'_, Postgres>,
    statement: &str,
    tenant: Option<Uuid>,
) -> Result<Result<bool, String>, sqlx::Error> {
    sqlx::query("SAVEPOINT probe")
        .execute(&mut **transaction)
        .await?;
    let query = sqlx::query_scalar::<_, bool>(statement);
    let query = match tenant {
        Some(tenant) => query.bind(tenant),
        None => query,
    };
    match query.fetch_one(&mut **transaction).await {
        Ok(visible) => {
            sqlx::query("RELEASE SAVEPOINT probe")
                .execute(&mut **transaction)
                .await?;
            Ok(Ok(visible))
        }
        Err(sqlx::Error::Database(error)) => {
            sqlx::query("ROLLBACK TO SAVEPOINT probe")
                .execute(&mut **transaction)
                .await?;
            Ok(Err(error
                .code()
                .map(|code| code.into_owned())
                .unwrap_or_default()))
        }
        Err(error) => Err(error),
    }
}

async fn readable(pool: &PgPool, table: &str) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT pg_catalog.to_regclass($1) IS NOT NULL \
                AND pg_catalog.has_table_privilege(pg_catalog.to_regclass($1), 'SELECT')",
    )
    .bind(table)
    .fetch_one(pool)
    .await
}

/// Recorded beside each backup, so a restore onto a mismatched install,
/// or of another dump than the one it describes, is refused before
/// anything is changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupManifest {
    pub format: u32,
    pub backend: String,
    /// The newest core migration the backed-up database had applied.
    pub schema: String,
    /// The version of the binary that wrote the manifest.
    pub binary_version: String,
    pub created_at: DateTime<Utc>,
    /// The SHA-256 of the dump, in lowercase hex.
    pub dump_sha256: String,
}

pub const BACKUP_MANIFEST_FORMAT: u32 = 1;

/// The manifest for the database the pool reaches and the dump whose
/// digest is `dump_sha256`, as `binary_version` writes it.
pub async fn backup_manifest(
    pool: &PgPool,
    binary_version: &str,
    dump_sha256: &str,
) -> Result<Option<BackupManifest>, sqlx::Error> {
    Ok(core_migrations(pool)
        .await?
        .map(|(schema, _)| BackupManifest {
            format: BACKUP_MANIFEST_FORMAT,
            backend: "postgres".to_owned(),
            schema,
            binary_version: binary_version.to_owned(),
            created_at: Utc::now(),
            dump_sha256: dump_sha256.to_owned(),
        }))
}

/// Why the dump whose digest is `dump_sha256` cannot be restored with this
/// binary onto `backend`.
pub fn check_restore(manifest: &BackupManifest, backend: &str, dump_sha256: &str) -> Vec<Finding> {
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
    let well_formed = manifest.dump_sha256.len() == 64
        && manifest
            .dump_sha256
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte));
    if !well_formed || manifest.dump_sha256 != dump_sha256 {
        findings.push(Finding::new(
            "restore.dump_mismatch",
            "the dump is not the one this manifest describes: it was changed, damaged or mixed up \
             with another backup's; restore a dump with its own manifest",
        ));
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
    match (
        migration_number(&manifest.schema),
        migration_number(CORE_MIGRATION_SENTINEL),
    ) {
        (Some(backup), Some(binary)) if backup > binary => findings.push(Finding::new(
            "restore.schema_newer",
            format!(
                "the backup is at migration {}, newer than this binary's {CORE_MIGRATION_SENTINEL}; \
                 install version {} or later before restoring",
                manifest.schema, manifest.binary_version
            ),
        )),
        (Some(_), Some(_)) => {}
        _ => findings.push(Finding::new(
            "restore.schema_unknown",
            "the manifest's schema is not a platform migration id; the manifest is damaged",
        )),
    }
    findings
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIGEST: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn manifest(schema: &str) -> BackupManifest {
        BackupManifest {
            format: BACKUP_MANIFEST_FORMAT,
            backend: "postgres".to_owned(),
            schema: schema.to_owned(),
            binary_version: "9.9.9".to_owned(),
            created_at: Utc::now(),
            dump_sha256: DIGEST.to_owned(),
        }
    }

    #[test]
    fn a_backup_from_this_schema_or_an_older_one_restores() {
        assert!(check_restore(&manifest(CORE_MIGRATION_SENTINEL), "postgres", DIGEST).is_empty());
        assert!(check_restore(&manifest("0001_core.sql"), "postgres", DIGEST).is_empty());
    }

    #[test]
    fn a_backup_from_a_newer_schema_is_refused_before_anything_changes() {
        let findings = check_restore(&manifest("9999_future.sql"), "postgres", DIGEST);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].code, "restore.schema_newer");
        assert!(findings[0].message.contains("9.9.9"));
    }

    #[test]
    fn a_backup_of_another_backend_is_refused() {
        let findings = check_restore(&manifest(CORE_MIGRATION_SENTINEL), "sqlite", DIGEST);
        assert_eq!(findings[0].code, "restore.backend_mismatch");
    }

    #[test]
    fn a_manifest_in_an_unknown_format_is_refused_alone() {
        let mut unknown = manifest("9999_future.sql");
        unknown.format = 2;
        let findings = check_restore(&unknown, "sqlite", "other");
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].code, "restore.unknown_format");
    }

    #[test]
    fn a_dump_other_than_the_manifests_is_refused() {
        let other = DIGEST.replace('0', "f");
        let findings = check_restore(&manifest(CORE_MIGRATION_SENTINEL), "postgres", &other);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].code, "restore.dump_mismatch");
        // An empty or malformed digest matches nothing, not even itself.
        let mut empty = manifest(CORE_MIGRATION_SENTINEL);
        empty.dump_sha256 = String::new();
        assert_eq!(
            check_restore(&empty, "postgres", "")[0].code,
            "restore.dump_mismatch"
        );
        let mut upper = manifest(CORE_MIGRATION_SENTINEL);
        upper.dump_sha256 = DIGEST.to_uppercase();
        assert_eq!(
            check_restore(&upper, "postgres", &DIGEST.to_uppercase())[0].code,
            "restore.dump_mismatch"
        );
    }

    /// A schema that is not a migration id must not pass by sorting
    /// before the binary's.
    #[test]
    fn a_manifest_whose_schema_is_not_a_migration_id_is_refused() {
        for schema in [
            "",
            "../0001_core.sql",
            "0001_core",
            "abcd_core.sql",
            "1_core.sql",
            "0001_.sql",
        ] {
            let findings = check_restore(&manifest(schema), "postgres", DIGEST);
            assert_eq!(
                findings
                    .iter()
                    .map(|finding| finding.code)
                    .collect::<Vec<_>>(),
                vec!["restore.schema_unknown"],
                "{schema:?}"
            );
        }
    }

    #[test]
    fn migration_ids_are_compared_by_number() {
        assert_eq!(migration_number("0001_core.sql"), Some(1));
        assert_eq!(
            migration_number("0059_plugin_capability_grants.sql"),
            Some(59)
        );
        // The newest core migration moves with every release; it must parse.
        assert!(migration_number(CORE_MIGRATION_SENTINEL).is_some());
        assert_eq!(migration_number("10000_more.sql"), None);
        assert_eq!(migration_number("0001_Core.sql"), None);
        // 0100 is newer than 0059 by number, whatever the collation.
        assert_eq!(
            compare_schema("0100_later.sql").map(|finding| finding.code),
            Some("preflight.schema_newer")
        );
    }

    #[test]
    fn the_plugin_ids_a_policy_names_are_found() {
        let policies = "(current_setting('app.plugin_id'::text, true) = 'platform.contacts'::text) \
                        ((tenant_id)::text = current_setting('app.tenant_id'::text, true)) \
                        (current_setting('app.plugin_id'::text, true) = ANY (ARRAY['acme.parcel-hq'::text, 'Not.An.Id'::text, 'plain'::text]))";
        assert_eq!(
            plugin_ids_in(policies).into_iter().collect::<Vec<_>>(),
            vec!["acme.parcel-hq".to_owned(), "platform.contacts".to_owned()]
        );
        assert!(plugin_ids_in("").is_empty());
        // An array literal names each of its elements.
        let array = "(current_setting('app.plugin_id'::text, true) = ANY ('{acme.braced,\"acme.quoted\"}'::text[]))";
        assert_eq!(
            plugin_ids_in(array).into_iter().collect::<Vec<_>>(),
            vec!["acme.braced".to_owned(), "acme.quoted".to_owned()]
        );
        // A quote in a quoted column name, or written twice inside an
        // earlier literal, does not shift which pieces are literals.
        let escaped = "(\"it's\" <> 'it''s') OR (current_setting('app.plugin_id'::text, true) = 'acme.parcels'::text)";
        assert_eq!(
            plugin_ids_in(escaped).into_iter().collect::<Vec<_>>(),
            vec!["acme.parcels".to_owned()]
        );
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
        assert_eq!(
            compare_schema("zz_not_a_migration").map(|finding| finding.code),
            Some("preflight.schema_unknown")
        );
    }
}
