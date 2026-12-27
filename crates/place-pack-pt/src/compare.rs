//! One source against another, field by field: whether the volunteer's copy
//! says what the statistics office's own files say.
//!
//! The two have no number for an address in common that is known to be the
//! same, so addresses are paired by where they stand and what they say.

use crate::names;
use crate::plane::{Point, Zone};
use crate::source::Address;
use crate::{streets, Texts};
use std::collections::{BTreeSet, HashMap};

pub const FIELDS: [&str; 6] = ["street", "house", "unit", "floor", "postcode", "locality"];
/// Metres apart that are still one place: the copy's degrees are rounded.
const NEAR: f64 = 1.0;
/// The fewest fields that are the same in two records of one address.
const FEWEST_SAME: usize = 3;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Comparison {
    pub first: usize,
    pub second: usize,
    /// All fields and the place are the same.
    pub same: usize,
    /// The same address, with a field that is not; how often each is not.
    pub changed: usize,
    pub changed_fields: [usize; 6],
    /// All fields are the same, and it stands elsewhere or nowhere.
    pub moved: usize,
    pub only_first: usize,
    /// Of the postcodes that the first has too.
    pub only_second: usize,
    /// Of postcodes that the first does not have, as when it is only one
    /// municipality's file.
    pub second_elsewhere: usize,
    /// The first few that differ.
    pub examples: Vec<String>,
}

impl Comparison {
    /// The two say the same of every address of the first's postcodes.
    pub fn is_same(&self) -> bool {
        self.same == self.first && self.only_second == 0 && self.first > 0
    }
}

type Fields = [u32; 6];

struct Record {
    fields: Fields,
    point: Option<Point>,
}

#[derive(Default)]
pub struct Records {
    list: Vec<Record>,
}

/// Collects the two sources, then compares them.
#[derive(Default)]
pub struct Comparer {
    texts: Texts,
    pub first: Records,
    pub second: Records,
    lost: bool,
}

/// A text for the examples. One that may name a person, or a home by whose
/// it is, is not written out: only streets of a kind of way, houses that are
/// a number to the end, and floors and units in the usual short forms.
fn said(texts: &Texts, field: usize, n: u32) -> &str {
    let text = texts.text(n);
    let shown = match FIELDS[field] {
        "street" => names::is_way(text),
        "house" => streets::door(text).is_some(),
        "unit" | "floor" => names::is_a_part(text),
        _ => true,
    };
    match shown || text.is_empty() {
        true => text,
        false => "(left out)",
    }
}

impl Comparer {
    pub fn add(&mut self, to_second: bool, address: &Address) {
        let postcode = address.postcode.map(|code| format!("{code:07}"));
        let texts = [
            address.street.as_str(),
            &address.house,
            &address.unit,
            &address.floor,
            postcode.as_deref().unwrap_or(""),
            &address.locality,
        ];
        let fields = texts.map(|text| {
            self.texts.number(text.trim()).unwrap_or_else(|| {
                self.lost = true;
                0
            })
        });
        let records = match to_second {
            true => &mut self.second,
            false => &mut self.first,
        };
        records.list.push(Record {
            fields,
            point: address.point,
        });
    }

    /// `None` when there were more different texts than are counted.
    pub fn compare(self, examples: usize) -> Option<Comparison> {
        if self.lost {
            return None;
        }
        let (first, second) = (self.first.list, self.second.list);
        let mut result = Comparison {
            first: first.len(),
            second: second.len(),
            ..Comparison::default()
        };
        let mut squares: HashMap<(Zone, i64, i64), Vec<usize>> = HashMap::new();
        for (n, record) in second.iter().enumerate() {
            if let Some(at) = record.point.map(square) {
                squares.entry(at).or_default().push(n);
            }
        }
        let mut taken = vec![false; second.len()];

        // First every pair that is the same in all, so that none of them is
        // taken for a changed neighbour of another.
        let left = first.iter().filter(|record| {
            let same = near(record, &second, &squares)
                .find(|(n, other)| !taken[*n] && other.fields == record.fields);
            let Some((n, _)) = same else {
                return true;
            };
            taken[n] = true;
            result.same += 1;
            false
        });
        let left: Vec<&Record> = left.collect();
        let left: Vec<&Record> = left
            .into_iter()
            .filter(|record| {
                let alike = |other: &Record| {
                    let pairs = record.fields.iter().zip(&other.fields);
                    pairs.filter(|(a, b)| a == b).count()
                };
                let best = near(record, &second, &squares)
                    .filter(|(n, _)| !taken[*n])
                    .map(|(n, other)| (alike(other), std::cmp::Reverse(n)))
                    .max()
                    .filter(|(alike, _)| *alike >= FEWEST_SAME);
                let Some((_, std::cmp::Reverse(n))) = best else {
                    return true;
                };
                taken[n] = true;
                result.changed += 1;
                let mut differ = Vec::new();
                let pairs = record.fields.iter().zip(&second[n].fields);
                for (field, (a, b)) in pairs.enumerate().filter(|(_, (a, b))| a != b) {
                    result.changed_fields[field] += 1;
                    let (a, b) = (said(&self.texts, field, *a), said(&self.texts, field, *b));
                    differ.push(format!("{} {a:?} is {b:?}", FIELDS[field]));
                }
                if result.examples.len() < examples {
                    result.examples.push(differ.join(", "));
                }
                false
            })
            .collect();

        // The rest by what they say alone.
        let mut says: HashMap<Fields, Vec<usize>> = HashMap::new();
        for (n, record) in second.iter().enumerate().filter(|(n, _)| !taken[*n]) {
            says.entry(record.fields).or_default().push(n);
        }
        for record in left {
            match says.get_mut(&record.fields).and_then(Vec::pop) {
                Some(n) => {
                    taken[n] = true;
                    result.moved += 1;
                }
                None => {
                    result.only_first += 1;
                    if result.examples.len() < examples {
                        let fields = record.fields.iter().enumerate();
                        let texts: Vec<&str> = fields
                            .map(|(field, n)| said(&self.texts, field, *n))
                            .collect();
                        result
                            .examples
                            .push(format!("only in the first: {texts:?}"));
                    }
                }
            }
        }
        let postcodes: BTreeSet<u32> = first.iter().map(|record| record.fields[4]).collect();
        for (record, _) in second.iter().zip(&taken).filter(|(_, taken)| !**taken) {
            match postcodes.contains(&record.fields[4]) {
                true => result.only_second += 1,
                false => result.second_elsewhere += 1,
            }
        }
        Some(result)
    }
}

fn square(point: Point) -> (Zone, i64, i64) {
    let side = |n: f64| (n / NEAR).floor() as i64;
    (point.zone, side(point.x), side(point.y))
}

/// The records of `all` that stand where `record` does.
fn near<'a>(
    record: &Record,
    all: &'a [Record],
    squares: &'a HashMap<(Zone, i64, i64), Vec<usize>>,
) -> impl Iterator<Item = (usize, &'a Record)> {
    let point = record.point;
    point.into_iter().flat_map(move |point| {
        let (zone, x, y) = square(point);
        (x - 1..=x + 1)
            .flat_map(move |x| (y - 1..=y + 1).map(move |y| (zone, x, y)))
            .filter_map(|at| squares.get(&at))
            .flatten()
            .filter_map(|n| Some((*n, all.get(*n)?)))
            .filter(move |(_, other)| {
                other
                    .point
                    .is_some_and(|o| (o.x - point.x).hypot(o.y - point.y) <= NEAR)
            })
    })
}
