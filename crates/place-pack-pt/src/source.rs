//! Addresses as a source writes them, and the volunteer's copy of the
//! statistics office's list. The office's own files are in [`crate::inspire`].

use crate::csv;
use crate::plane::Point;
use std::io::{self, BufRead};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum SourceError {
    #[error("the source could not be read: {0}")]
    Read(#[from] io::Error),
    #[error("line {0} of the source is not an address: {1}")]
    Line(u64, &'static str),
    #[error("the source's XML is not well formed at byte {0}: {1}")]
    Xml(u64, String),
    #[error("the source is not the address theme's GML: {0}")]
    Schema(String),
}

/// One address, with its words as the source has them.
#[derive(Debug, Clone, PartialEq)]
pub struct Address {
    pub street: String,
    pub house: String,
    pub unit: String,
    pub floor: String,
    /// The number its digits make; `None` when it is not seven digits.
    pub postcode: Option<u32>,
    pub locality: String,
    /// `None` when it is nowhere near Portugal.
    pub point: Option<Point>,
}

/// What is done with each address.
pub type Each<'a> = &'a mut dyn FnMut(Address);

/// `1234-567` or `1234567`.
pub(crate) fn postcode(text: &str) -> Option<u32> {
    let digits = match text.split_once('-') {
        Some((four, three)) if four.len() == 4 && three.len() == 3 => format!("{four}{three}"),
        Some(_) => return None,
        None => text.to_owned(),
    };
    let seven = digits.len() == 7 && digits.bytes().all(|b| b.is_ascii_digit());
    digits.parse().ok().filter(|_| seven)
}

const COLUMNS: [&str; 9] = [
    "id", "street", "house", "unit", "floor", "postcode", "city", "lon", "lat",
];

/// The volunteer's copy: one line for each address, under the names of its
/// columns.
pub fn read_copy(mut source: impl BufRead, each: Each<'_>) -> Result<(), SourceError> {
    let mut line = String::new();
    source.read_line(&mut line)?;
    let head = line.trim_start_matches('\u{feff}').trim_end();
    if csv::values(head).is_none_or(|names| names != COLUMNS) {
        return Err(SourceError::Line(1, "its columns are not the known ones"));
    }
    for n in 2.. {
        line.clear();
        if source.read_line(&mut line)? == 0 {
            break;
        }
        let wrong = |what| SourceError::Line(n, what);
        let cells = csv::values(line.trim_end_matches(['\r', '\n']))
            .ok_or(wrong("its quotes do not match"))?;
        let Ok([_, street, house, unit, floor, code, locality, longitude, latitude]) =
            <[String; 9]>::try_from(cells)
        else {
            return Err(wrong("it does not have nine values"));
        };
        let number = |text: &str| {
            text.parse::<f64>()
                .map_err(|_| wrong("its position is not a number"))
        };
        each(Address {
            street,
            house,
            unit,
            floor,
            postcode: postcode(&code),
            locality,
            point: Point::of_degrees(number(&longitude)?, number(&latitude)?),
        });
    }
    Ok(())
}
