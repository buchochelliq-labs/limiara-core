//! Derives `CORE_MIGRATION_SENTINEL` from the newest file in `migrations/`,
//! so adding a migration is adding one file and nothing else.

use std::path::Path;
use std::process::ExitCode;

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
    let directory = Path::new(&manifest).join("migrations");
    // Cargo reruns this script when a file in the directory is added,
    // removed or changed.
    println!("cargo:rerun-if-changed=migrations");
    println!("cargo:rerun-if-changed=build.rs");

    let mut names = Vec::new();
    let entries = std::fs::read_dir(&directory)
        .map_err(|error| format!("cannot list {}: {error}", directory.display()))?;
    for entry in entries {
        let entry =
            entry.map_err(|error| format!("cannot list {}: {error}", directory.display()))?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|name| format!("{name:?} in migrations/ is not a UTF-8 file name"))?;
        if !name.ends_with(".sql") {
            continue;
        }
        if !is_migration_name(&name) {
            return Err(format!(
                "migrations/{name} is not named NNNN_name.sql \
                 (four digits, then lowercase letters, digits and underscores)"
            ));
        }
        names.push(name);
    }
    names.sort();
    for pair in names.windows(2) {
        if pair[0][..4] == pair[1][..4] {
            return Err(format!(
                "migrations/{} and migrations/{} have the same number; \
                 renumber the newer one above every other migration",
                pair[0], pair[1]
            ));
        }
    }
    let newest = names
        .last()
        .ok_or_else(|| format!("{} holds no migration", directory.display()))?;
    let target = Path::new(&out).join("core_migration_sentinel.rs");
    std::fs::write(&target, format!("{newest:?}\n"))
        .map_err(|error| format!("cannot write {}: {error}", target.display()))
}

/// `NNNN_name.sql`: four digits, an underscore, then lowercase letters,
/// digits and underscores.
fn is_migration_name(name: &str) -> bool {
    let Some(stem) = name.strip_suffix(".sql") else {
        return false;
    };
    let bytes = stem.as_bytes();
    bytes.len() > 5
        && bytes[..4].iter().all(u8::is_ascii_digit)
        && bytes[4] == b'_'
        && bytes[5..]
            .iter()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'_')
}
