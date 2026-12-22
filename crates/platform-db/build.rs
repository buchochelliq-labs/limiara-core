//! Derives `CORE_MIGRATION_SENTINEL` from the newest file in `migrations/`,
//! so adding a migration is adding one file and nothing else.

use std::path::Path;
use std::process::ExitCode;

mod migration_files;

fn main() -> ExitCode {
    match generate() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("platform-db build script: {message}");
            ExitCode::FAILURE
        }
    }
}

fn generate() -> Result<(), String> {
    let manifest = std::env::var("CARGO_MANIFEST_DIR")
        .map_err(|_| "CARGO_MANIFEST_DIR is not set".to_owned())?;
    let out = std::env::var("OUT_DIR").map_err(|_| "OUT_DIR is not set".to_owned())?;
    // Cargo reruns this script when a file in the directory is added,
    // removed or changed.
    println!("cargo:rerun-if-changed=migrations");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=migration_files.rs");

    let files = migration_files::list(
        &Path::new(&manifest).join("migrations"),
        &migration_files::Rules {
            label: "migrations",
            above: None,
            may_be_missing: false,
        },
    )?;
    let newest = files
        .last()
        .ok_or_else(|| "migrations/ holds no migration".to_owned())?;
    let target = Path::new(&out).join("core_migration_sentinel.rs");
    std::fs::write(&target, format!("{newest:?}\n"))
        .map_err(|error| format!("cannot write {}: {error}", target.display()))
}
