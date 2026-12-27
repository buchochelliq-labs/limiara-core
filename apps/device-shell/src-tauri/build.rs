use std::path::{Path, PathBuf};

#[path = "build/place_lists.rs"]
mod place_lists;

/// The environment variable that names the folder with the place lists. Its
/// name begins with TAURI because an iOS or Android build runs cargo from
/// Xcode or Gradle, and the Tauri CLI hands on only variables that do.
const FOLDER: &str = "TAURI_PLACE_LISTS";

fn main() -> Result<(), String> {
    let out = std::env::var_os("OUT_DIR").ok_or("no OUT_DIR")?;
    println!("cargo:rerun-if-env-changed={}", FOLDER);
    println!("cargo:rerun-if-changed=place-lists.json");
    println!("cargo:rerun-if-changed=build/place_lists.rs");
    let folder = std::env::var_os(FOLDER)
        .filter(|folder| !folder.is_empty())
        .map(PathBuf::from);
    let table = std::fs::read_to_string("place-lists.json").map_err(|error| error.to_string())?;
    let entries = place_lists::entries(&table)?;
    if let Some(folder) = &folder {
        for entry in &entries {
            let file = folder.join(&entry.file);
            println!("cargo:rerun-if-changed={}", file.display());
        }
    }
    place_lists::build(&entries, folder.as_deref(), Path::new(&out))?;
    tauri_build::build();
    Ok(())
}
