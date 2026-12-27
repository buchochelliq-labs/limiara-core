//! `unzip -p opname_csv_gb.zip 'Data/*.csv' | place-pack-gb 2026-10 gb.places`
//!
//! Writes the pack, reads it back, and says on standard output what was
//! made, its size and its SHA-256.

#![forbid(unsafe_code)]

use std::process::ExitCode;

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [release, file] = arguments.as_slice() else {
        eprintln!("usage: place-pack-gb RELEASE FILE < rows, with RELEASE such as 2026-10");
        return ExitCode::from(2);
    };
    match run(release, file) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("place-pack-gb: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run(release: &str, file: &str) -> Result<(), Box<dyn std::error::Error>> {
    let (draft, report) = place_pack_gb::build(std::io::stdin().lock(), release)?;
    let bytes = place_pack::write(&draft)?;
    place_pack::Pack::read(&bytes)?;
    std::fs::write(file, &bytes)?;
    println!("{report:#?}");
    println!("{} bytes", bytes.len());
    println!("sha256 {}", place_pack::Pack::digest(&bytes));
    Ok(())
}
