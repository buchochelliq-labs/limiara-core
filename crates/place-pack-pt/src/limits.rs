//! The parishes and where they end.
//!
//! The official limits come as GeoPackage files, which are SQLite databases.
//! Reading one here would bring a database engine into the build for a single
//! query, so the query is made outside, with SQLite's own program, and this
//! reads the rows it prints:
//!
//! ```text
//! sqlite3 -readonly -csv FILE.gpkg "select dtmnfr, freguesia,
//!   designacao_simplificada, municipio, distrito_ilha, hex(geom)
//!   from TABLE_freguesias" >> limits.csv
//! ```
//!
//! The outline is the file's own bytes, unchanged, and is read here with
//! every count checked.

use crate::csv;
use crate::plane::{Point, Zone};
use std::collections::BTreeMap;
use std::io::BufRead;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum LimitsError {
    #[error("the limits could not be read: {0}")]
    Read(#[from] std::io::Error),
    #[error("line {0} of the limits is not a parish: {1}")]
    Line(usize, &'static str),
    #[error("parish {0} is there twice")]
    Twice(String),
    #[error("the limits have no parish")]
    Empty,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Parish {
    /// Its official code; the first four digits are its municipality's.
    pub code: String,
    pub name: String,
    pub short_name: String,
    pub municipality: String,
    /// The district, or the island.
    pub district: String,
}

impl Parish {
    pub fn municipality_code(&self) -> &str {
        self.code.get(..4).unwrap_or(&self.code)
    }
}

/// Metres of a band of an outline: only the lines that cross the band a
/// point is in are looked at.
const BAND: f64 = 100.0;
/// Metres of a side of the squares that say which parishes are near.
const SQUARE: f64 = 1000.0;
/// No parish is so tall: an outline that is would only take memory.
const MOST_BANDS: f64 = 10_000.0;

type Line = [f64; 4];

struct Outline {
    zone: Zone,
    /// Least x, least y, most x, most y.
    bounds: [f64; 4],
    bands: Vec<Vec<Line>>,
}

pub struct Limits {
    /// By code.
    pub parishes: Vec<Parish>,
    outlines: Vec<Outline>,
    near: BTreeMap<(Zone, i64, i64), Vec<usize>>,
}

fn square(n: f64) -> i64 {
    (n / SQUARE).floor() as i64
}

impl Limits {
    pub fn read(source: impl BufRead) -> Result<Self, LimitsError> {
        let mut read = Vec::new();
        for (n, line) in source.lines().enumerate() {
            let line = line?;
            let wrong = |what| LimitsError::Line(n + 1, what);
            let cells = csv::values(line.trim_end()).ok_or(wrong("its quotes do not match"))?;
            let [code, name, short_name, municipality, district, outline] = cells.as_slice() else {
                return Err(wrong("it does not have six values"));
            };
            // A municipality with many parishes has run out of digits: "0302FA".
            let known = |(n, b): (usize, u8)| b.is_ascii_digit() || n > 3 && b.is_ascii_uppercase();
            if code.len() != 6 || !code.bytes().enumerate().all(known) {
                return Err(wrong("its code is not one of a parish"));
            }
            if name.is_empty() || municipality.is_empty() {
                return Err(wrong("it has no name"));
            }
            let outline = Outline::read(&unhex(outline).ok_or(wrong("its outline is not hex"))?)
                .ok_or(wrong("its outline does not read"))?;
            let short_name = match short_name.is_empty() {
                true => name,
                false => short_name,
            };
            let parish = Parish {
                code: code.clone(),
                name: name.clone(),
                short_name: short_name.clone(),
                municipality: municipality.clone(),
                district: district.clone(),
            };
            read.push((parish, outline));
        }
        if read.is_empty() {
            return Err(LimitsError::Empty);
        }
        read.sort_by(|a, b| a.0.cmp(&b.0));
        if let Some(pair) = read
            .windows(2)
            .find(|pair| pair[0].0.code == pair[1].0.code)
        {
            return Err(LimitsError::Twice(pair[0].0.code.clone()));
        }
        let (parishes, outlines): (Vec<_>, Vec<Outline>) = read.into_iter().unzip();
        let mut near: BTreeMap<_, Vec<usize>> = BTreeMap::new();
        for (n, outline) in outlines.iter().enumerate() {
            let [x, y, to_x, to_y] = outline.bounds.map(square);
            for x in x..=to_x {
                for y in y..=to_y {
                    near.entry((outline.zone, x, y)).or_default().push(n);
                }
            }
        }
        Ok(Self {
            parishes,
            outlines,
            near,
        })
    }

    /// The parish a point is in, as its place in [`Self::parishes`].
    pub fn parish(&self, point: Point) -> Option<usize> {
        let near = self
            .near
            .get(&(point.zone, square(point.x), square(point.y)))?;
        near.iter()
            .copied()
            .find(|n| self.outlines.get(*n).is_some_and(|o| o.has(point)))
    }
}

impl Outline {
    /// A GeoPackage outline: its own header, then "well-known binary".
    fn read(bytes: &[u8]) -> Option<Self> {
        let mut bytes = Reader(bytes);
        if bytes.take(3)? != b"GP\0" {
            return None;
        }
        let flags = bytes.take(1)?.first().copied()?;
        let srs = bytes.whole(flags & 1 == 1)?;
        let bounds = [0, 32, 48, 48, 64].get(usize::from(flags >> 1 & 7))?;
        bytes.take(*bounds)?;
        let mut rings = Vec::new();
        bytes.shape(&mut rings, 0)?;
        if !bytes.0.is_empty() {
            return None;
        }
        Self::of(Zone::of_epsg(srs)?, &rings)
    }

    fn of(zone: Zone, rings: &[Vec<[f64; 2]>]) -> Option<Self> {
        let all = || rings.iter().flatten();
        if all().next().is_none() || !all().flatten().all(|n| n.is_finite() && n.abs() < 1e7) {
            return None;
        }
        let least = |i: usize| {
            all()
                .filter_map(|p| p.get(i))
                .copied()
                .fold(f64::MAX, f64::min)
        };
        let most = |i: usize| {
            all()
                .filter_map(|p| p.get(i))
                .copied()
                .fold(f64::MIN, f64::max)
        };
        let bounds = [least(0), least(1), most(0), most(1)];
        let band = |y: f64| ((y - bounds[1]) / BAND).floor();
        if band(bounds[3]) > MOST_BANDS || (bounds[2] - bounds[0]) / BAND > MOST_BANDS {
            return None;
        }
        let mut bands = vec![Vec::new(); band(bounds[3]) as usize + 1];
        for ring in rings {
            for pair in ring.windows(2) {
                let ([x, y], [to_x, to_y]) = (pair[0], pair[1]);
                let (from, to) = (band(y.min(to_y)) as usize, band(y.max(to_y)) as usize);
                for band in bands.get_mut(from..=to)? {
                    band.push([x, y, to_x, to_y]);
                }
            }
        }
        Some(Self {
            zone,
            bounds,
            bands,
        })
    }

    /// Whether the point is inside: a line from it to the east crosses the
    /// outline an odd number of times.
    fn has(&self, point: Point) -> bool {
        let [x, y, to_x, to_y] = self.bounds;
        if point.x < x || point.x > to_x || point.y < y || point.y > to_y {
            return false;
        }
        let lines = self.bands.get(((point.y - y) / BAND) as usize);
        let crossed = lines.into_iter().flatten().filter(|[x, y, to_x, to_y]| {
            (*y > point.y) != (*to_y > point.y)
                && point.x < (point.y - y) / (to_y - y) * (to_x - x) + x
        });
        crossed.count() % 2 == 1
    }
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    let digit = |b: &u8| {
        char::from(*b)
            .to_digit(16)
            .and_then(|n| u8::try_from(n).ok())
    };
    if !text.len().is_multiple_of(2) {
        return None;
    }
    text.as_bytes()
        .chunks_exact(2)
        .map(|pair| Some(digit(&pair[0])? << 4 | digit(&pair[1])?))
        .collect()
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (taken, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        Some(taken)
    }

    fn whole(&mut self, little: bool) -> Option<u32> {
        let bytes = self.take(4)?.try_into().ok()?;
        Some(match little {
            true => u32::from_le_bytes(bytes),
            false => u32::from_be_bytes(bytes),
        })
    }

    /// A polygon, or several in one, whose rings are added to `rings`.
    /// Which ring is a hole does not matter to counting what is crossed.
    fn shape(&mut self, rings: &mut Vec<Vec<[f64; 2]>>, depth: usize) -> Option<()> {
        const POLYGON: u32 = 3;
        const POLYGONS: u32 = 6;
        let little = match self.take(1)?.first()? {
            0 => false,
            1 => true,
            _ => return None,
        };
        let kind = self.whole(little)?;
        // Heights and measures come after x and y and are not used.
        let wide = match kind / 1000 {
            0 => 2,
            1 | 2 => 3,
            3 => 4,
            _ => return None,
        };
        let count = self.whole(little)?;
        for _ in 0..count {
            match kind % 1000 {
                POLYGONS if depth == 0 => self.shape(rings, 1)?,
                POLYGON => {
                    let points = usize::try_from(self.whole(little)?).ok()?;
                    let bytes = self.take(points.checked_mul(8 * wide)?)?;
                    let number = |bytes: &[u8]| {
                        let bytes = bytes.try_into().ok()?;
                        Some(match little {
                            true => f64::from_le_bytes(bytes),
                            false => f64::from_be_bytes(bytes),
                        })
                    };
                    let ring: Option<Vec<[f64; 2]>> = bytes
                        .chunks_exact(8 * wide)
                        .map(|p| Some([number(p.get(..8)?)?, number(p.get(8..16)?)?]))
                        .collect();
                    let ring = ring?;
                    if ring.first() != ring.last() {
                        return None;
                    }
                    rings.push(ring);
                }
                _ => return None,
            }
        }
        Some(())
    }
}
