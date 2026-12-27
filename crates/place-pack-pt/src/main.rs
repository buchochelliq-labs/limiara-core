//! `place-pack-pt build 2026-10 limits.csv SOURCE pt.places` writes the pack,
//! reads it back, and says on standard output what was made, its size and
//! its SHA-256.
//!
//! `place-pack-pt compare SOURCE SOURCE [EXAMPLES]` says how two sources
//! differ. It ends with 1 when they do.
//!
//! A SOURCE is a folder of the statistics office's files, one `.gml` or
//! `.xml` for each municipality, or the volunteer's copy as a `.csv`; `-` is
//! that copy on standard input: `unzip -p pt_addresses.csv.zip | …`.

#![forbid(unsafe_code)]

use place_pack_pt::compare::{Comparer, FIELDS};
use place_pack_pt::limits::Limits;
use place_pack_pt::source::Address;
use place_pack_pt::{inspire, source, Builder};
use std::error::Error;
use std::fs::File;
use std::io::BufReader;
use std::path::PathBuf;
use std::process::ExitCode;

const USAGE: &str = "usage: place-pack-pt build RELEASE LIMITS.csv SOURCE FILE
       place-pack-pt compare SOURCE SOURCE [EXAMPLES]
SOURCE is a folder of GML files, a .csv file, or - for one on standard input";

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    let done = match arguments[..] {
        ["build", release, limits, source, file] => build(release, limits, source, file),
        ["compare", first, second] => compare(first, second, 0),
        ["compare", first, second, examples] => match examples.parse() {
            Ok(examples) => compare(first, second, examples),
            Err(_) => return usage(),
        },
        _ => return usage(),
    };
    done.unwrap_or_else(|error| {
        eprintln!("place-pack-pt: {error}");
        ExitCode::FAILURE
    })
}

fn usage() -> ExitCode {
    eprintln!("{USAGE}");
    ExitCode::from(2)
}

fn build(
    release: &str,
    limits: &str,
    source: &str,
    file: &str,
) -> Result<ExitCode, Box<dyn Error>> {
    let limits = Limits::read(BufReader::new(File::open(limits)?))?;
    let mut builder = Builder::new(&limits, release)?;
    read(source, &mut |address| builder.add(address))?;
    let (draft, report) = builder.finish()?;
    let bytes = place_pack::write(&draft)?;
    place_pack::Pack::read(&bytes)?;
    std::fs::write(file, &bytes)?;
    println!("{report:#?}");
    println!("{} bytes", bytes.len());
    println!("sha256 {}", place_pack::Pack::digest(&bytes));
    Ok(ExitCode::SUCCESS)
}

fn compare(first: &str, second: &str, examples: usize) -> Result<ExitCode, Box<dyn Error>> {
    let mut comparer = Comparer::default();
    read(first, &mut |address| comparer.add(false, &address))?;
    read(second, &mut |address| comparer.add(true, &address))?;
    let result = comparer
        .compare(examples)
        .ok_or("the sources have more different texts than are counted")?;
    println!("{result:#?}");
    for (field, times) in FIELDS.iter().zip(result.changed_fields) {
        println!("{field}: {times} differ");
    }
    Ok(match result.is_same() {
        true => ExitCode::SUCCESS,
        false => ExitCode::FAILURE,
    })
}

fn read(source: &str, each: &mut dyn FnMut(Address)) -> Result<(), Box<dyn Error>> {
    if source == "-" {
        return Ok(source::read_copy(std::io::stdin().lock(), each)?);
    }
    let path = PathBuf::from(source);
    if !path.is_dir() {
        return Ok(source::read_copy(BufReader::new(File::open(path)?), each)?);
    }
    let mut files = Vec::new();
    for entry in std::fs::read_dir(path)? {
        let path = entry?.path();
        if path.extension().is_some_and(|e| e == "gml" || e == "xml") {
            files.push(path);
        }
    }
    files.sort();
    if files.is_empty() {
        return Err("the folder has no .gml or .xml file".into());
    }
    for file in files {
        inspire::read(BufReader::new(File::open(&file)?), each)
            .map_err(|error| format!("{}: {error}", file.display()))?;
    }
    Ok(())
}
