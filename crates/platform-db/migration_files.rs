// Lists a directory of migrations named `NNNN_name.sql`.
//
// Shared by the build scripts of `platform-db` and `platform-objects`
// (each includes this file), and unit-tested from `platform-objects`
// (`store::sqlite::tests`). It only lists names: it reads no file.

use std::path::Path;

/// How a directory is listed.
pub struct Rules<'a> {
    /// What to call the directory in a message.
    pub label: &'a str,
    /// Every file must be numbered above this, when set.
    pub above: Option<u32>,
    /// Whether a directory that is not there lists as empty.
    pub may_be_missing: bool,
}

/// The `.sql` files directly in `directory`, in file-name order. Files
/// with another extension are ignored. A file that would be skipped or run
/// out of order is an error instead: a name that is not `NNNN_name.sql`, a
/// link or a directory, a repeated number, or a number not above
/// `rules.above`.
pub fn list(directory: &Path, rules: &Rules<'_>) -> Result<Vec<String>, String> {
    let label = rules.label;
    let entries = match std::fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if rules.may_be_missing && error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Vec::new())
        }
        Err(error) => return Err(format!("cannot list {label}/: {error}")),
    };
    let mut files = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| format!("cannot list {label}/: {error}"))?;
        let file = entry
            .file_name()
            .into_string()
            .map_err(|file| format!("{file:?} in {label}/ is not a UTF-8 file name"))?;
        if !file.ends_with(".sql") {
            continue;
        }
        let Some(number) = number(&file) else {
            return Err(format!(
                "{label}/{file} is not named NNNN_name.sql \
                 (four digits, then lowercase letters, digits and underscores)"
            ));
        };
        // A link could name a file outside the directory, so only plain
        // files are migrations. `file_type` does not follow links.
        let kind = entry
            .file_type()
            .map_err(|error| format!("cannot read {label}/{file}: {error}"))?;
        if !kind.is_file() {
            return Err(format!(
                "{label}/{file} is not a plain file; a migration is never a link or a directory"
            ));
        }
        if let Some(above) = rules.above {
            if number <= above {
                return Err(format!(
                    "{label}/{file} must be numbered above {above:04}: \
                     the steps up to {above:04} are frozen"
                ));
            }
        }
        files.push(file);
    }
    files.sort();
    for pair in files.windows(2) {
        if number(&pair[0]) == number(&pair[1]) {
            return Err(format!(
                "{label}/{} and {label}/{} have the same number; \
                 renumber the newer one above every other migration",
                pair[0], pair[1]
            ));
        }
    }
    Ok(files)
}

/// The number of a file named `NNNN_name.sql`: four digits, an underscore,
/// then lowercase letters, digits and underscores.
pub fn number(file: &str) -> Option<u32> {
    let bytes = file.strip_suffix(".sql")?.as_bytes();
    let named = bytes.len() > 5
        && bytes[..4].iter().all(u8::is_ascii_digit)
        && bytes[4] == b'_'
        && bytes[5..]
            .iter()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'_');
    if !named {
        return None;
    }
    file[..4].parse().ok()
}
