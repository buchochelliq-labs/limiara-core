//! Operator commands for backing up and restoring a server (#338). Each
//! answers JSON on standard output and an exit status: 0 when the check
//! passes, 1 when it finds a problem, 2 when it was called wrongly.
//!
//! - `preflight` checks the server the configured database URL reaches
//!   before it takes traffic: the schema version against this binary, the
//!   roles, forced row-level security, and tenant isolation as the API's
//!   own role.
//! - `backup-manifest DUMP` prints the manifest to keep beside a backup:
//!   the backend, the schema version, this binary's version and the
//!   dump's SHA-256.
//! - `restore-check MANIFEST DUMP` refuses a backup this install cannot
//!   take, or a dump that is not the manifest's, before anything is
//!   restored. It reads no database.
//!
//! Nothing they print holds a credential or tenant data.

use platform_config::{DatabaseBackend, Settings};
use platform_db::preflight::{self, BackupManifest, Finding};
use serde_json::json;
use std::time::Duration;

pub(crate) const COMMANDS: [&str; 3] = ["preflight", "backup-manifest", "restore-check"];

const BINARY_VERSION: &str = env!("CARGO_PKG_VERSION");

const USAGE: &str =
    "usage: api preflight | api backup-manifest DUMP | api restore-check MANIFEST DUMP";

pub(crate) async fn command(name: &str, arguments: &[String]) -> i32 {
    let settings = match Settings::load() {
        Ok(settings) => settings,
        Err(_) => {
            return failed(vec![Finding {
                code: "operations.configuration",
                message: "the configuration could not be loaded; check PLATFORM_DEFAULT_CONFIG_FILE, PLATFORM_CONFIG_FILE and the PLATFORM__ variables".to_owned(),
            }]);
        }
    };
    let backend = match settings.platform.database.backend {
        DatabaseBackend::Postgres => "postgres",
        DatabaseBackend::Sqlite => "sqlite",
    };
    match (name, arguments) {
        ("restore-check", [manifest, dump]) => restore_check(manifest, dump, backend),
        ("preflight", []) | ("backup-manifest", [_]) if backend != "postgres" => {
            failed(vec![Finding {
                code: "operations.backend_unavailable",
                message: format!(
                    "the server does not run on {backend} yet, so there is nothing to check; see docs/operations/backup-restore.md"
                ),
            }])
        }
        ("preflight", []) => match pool(&settings) {
            Ok(pool) => match preflight::preflight(&pool).await {
                Ok(report) => {
                    let passed = report.passed();
                    println!("{}", json!({ "data": report }));
                    if passed {
                        0
                    } else {
                        1
                    }
                }
                Err(error) => unreachable_database(&error),
            },
            Err(error) => unreachable_database(&error),
        },
        ("backup-manifest", [dump]) => match (digest(dump), pool(&settings)) {
            (Err(finding), _) => failed(vec![finding]),
            (Ok(_), Err(error)) => unreachable_database(&error),
            (Ok(digest), Ok(pool)) => match preflight::backup_manifest(&pool, BINARY_VERSION, &digest).await {
                Ok(Some(manifest)) => {
                    println!("{}", json!(manifest));
                    0
                }
                Ok(None) => failed(vec![Finding {
                    code: "preflight.schema_missing",
                    message: "the database holds no platform migrations, so there is nothing to back up".to_owned(),
                }]),
                Err(error) => unreachable_database(&error),
            },
        },
        _ => {
            eprintln!("{USAGE}");
            2
        }
    }
}

/// The SHA-256 of the file at `path`, read in pieces, in lowercase hex.
fn digest(path: &str) -> Result<String, Finding> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let unreadable = || Finding {
        code: "restore.dump_unreadable",
        message: format!("{path} could not be read"),
    };
    let mut file = std::fs::File::open(path).map_err(|_| unreadable())?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0_u8; 1 << 20];
    loop {
        let read = file.read(&mut buffer).map_err(|_| unreadable())?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

fn restore_check(path: &str, dump: &str, backend: &str) -> i32 {
    let manifest = std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<BackupManifest>(&bytes).ok());
    let Some(manifest) = manifest else {
        return failed(vec![Finding {
            code: "restore.manifest_unreadable",
            message: format!("{path} is not a backup manifest this binary can read"),
        }]);
    };
    let digest = match digest(dump) {
        Ok(digest) => digest,
        Err(finding) => return failed(vec![finding]),
    };
    let findings = preflight::check_restore(&manifest, backend, &digest);
    if findings.is_empty() {
        println!(
            "{}",
            json!({ "data": {
                "backend": backend,
                "schema": manifest.schema,
                "backup_binary_version": manifest.binary_version,
                "binary_version": BINARY_VERSION,
            }})
        );
        0
    } else {
        failed(findings)
    }
}

fn pool(settings: &Settings) -> Result<sqlx::PgPool, sqlx::Error> {
    platform_db::connect_lazy(
        &settings.platform.database.url,
        1,
        Duration::from_millis(settings.platform.database.acquire_timeout_ms),
    )
    .map_err(|platform_db::DbError::Sqlx(error)| error)
}

/// The database could not be read. Only the kind of failure is printed:
/// a driver's message can name the host or the user it tried.
fn unreachable_database(error: &sqlx::Error) -> i32 {
    let kind = match error {
        sqlx::Error::Database(database) => database
            .code()
            .map(|code| format!("database error {code}"))
            .unwrap_or_else(|| "database error".to_owned()),
        sqlx::Error::PoolTimedOut => "timed out connecting".to_owned(),
        sqlx::Error::Io(_) | sqlx::Error::Tls(_) => "could not connect".to_owned(),
        sqlx::Error::Configuration(_) => "the database URL is not valid".to_owned(),
        _ => "could not read the database".to_owned(),
    };
    failed(vec![Finding {
        code: "operations.database_unavailable",
        message: format!("{kind}; check the database URL and that the server is running"),
    }])
}

fn failed(findings: Vec<Finding>) -> i32 {
    println!("{}", json!({ "findings": findings }));
    1
}
