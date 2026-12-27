//! Puts the place lists into the app when it is built (ADR 0046 §4.5).
//!
//! `place-lists.json` names each list with its size and SHA-256. The files
//! are not in this repository: `LIMIARA_PLACE_LISTS` names the folder a build
//! takes them from. Without it the app has no lists and builds all the same. With it,
//! a list that is missing, or is not the one named, fails the build.

use flate2::{write::ZlibEncoder, Compression};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::Path;

/// The Rust source that is written, for `src/place_lists.rs` to include.
pub const SOURCE: &str = "place_lists.rs";

/// One list `place-lists.json` names.
#[derive(Debug, PartialEq, Eq)]
pub struct Entry {
    /// ISO 3166-1 alpha-2.
    pub country: String,
    pub file: String,
    pub size: u64,
    pub sha256: String,
}

/// The lists in the text of `place-lists.json`.
pub fn entries(table: &str) -> Result<Vec<Entry>, String> {
    let table: Value =
        serde_json::from_str(table).map_err(|error| format!("place-lists.json: {error}"))?;
    let lists = table["lists"]
        .as_array()
        .ok_or("place-lists.json has no lists")?;
    lists.iter().map(entry).collect()
}

fn entry(list: &Value) -> Result<Entry, String> {
    let text = |key: &str| list[key].as_str().unwrap_or_default().to_owned();
    let entry = Entry {
        country: text("country"),
        file: text("file"),
        size: list["size"].as_u64().unwrap_or(0),
        sha256: text("sha256"),
    };
    let plain = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '.';
    let country = entry.country.len() == 2 && entry.country.chars().all(|c| c.is_ascii_uppercase());
    let file =
        !entry.file.starts_with('.') && !entry.file.is_empty() && entry.file.chars().all(plain);
    let digest = entry.sha256.len() == 64
        && entry
            .sha256
            .chars()
            .all(|c| matches!(c, '0'..='9' | 'a'..='f'));
    if country && file && digest && entry.size > 0 {
        Ok(entry)
    } else {
        Err(format!("place-lists.json: not a list: {list}"))
    }
}

/// Checks the files in `folder` and writes them, compressed, into `out`
/// with the source that names them. Without a folder the source names none.
pub fn build(entries: &[Entry], folder: Option<&Path>, out: &Path) -> Result<(), String> {
    let mut source = String::from("&[\n");
    for entry in folder.map(|_| entries).unwrap_or_default() {
        let file = folder.unwrap_or(out).join(&entry.file);
        let failed = |why: &dyn std::fmt::Display| format!("{}: {why}", file.display());
        let bytes = std::fs::read(&file).map_err(|error| failed(&error))?;
        if bytes.len() as u64 != entry.size {
            return Err(failed(&format!(
                "it has {} bytes and place-lists.json says {}",
                bytes.len(),
                entry.size
            )));
        }
        let mut digest = String::new();
        for byte in Sha256::digest(&bytes) {
            let _ = write!(digest, "{byte:02x}");
        }
        if digest != entry.sha256 {
            return Err(failed(&format!(
                "its SHA-256 is {digest} and place-lists.json says {}",
                entry.sha256
            )));
        }
        let packed = out.join(&entry.file);
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::best());
        encoder.write_all(&bytes).map_err(|error| failed(&error))?;
        let bytes = encoder.finish().map_err(|error| failed(&error))?;
        std::fs::write(&packed, bytes).map_err(|error| failed(&error))?;
        let _ = writeln!(
            source,
            "    BuiltIn {{ country: {:?}, size: {}, sha256: {:?}, packed: include_bytes!({:?}) }},",
            entry.country, entry.size, entry.sha256, packed
        );
    }
    source.push_str("]\n");
    std::fs::write(out.join(SOURCE), source).map_err(|error| error.to_string())
}
