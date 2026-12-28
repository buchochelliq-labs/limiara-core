//! What a street has beyond its name: its postcodes and door numbers.
//!
//! There are millions of them, so they are not in tables but in a run of
//! small numbers for each area, each written in as few bytes as it needs
//! (seven bits a byte, the smallest first, the top bit on all but the last):
//!
//! - the lowest postcode of the area, which the others are counted from;
//! - how many postcodes its addresses without a street have, and each;
//! - for each street: how many postcodes, and each, always as the distance
//!   from the one before; then for each of them how many door numbers, and
//!   each as twice the distance from the one before, plus one when it has
//!   more than digits ("12 A"), whose number in the suffixes follows.

use crate::PackError;
use std::collections::{BTreeMap, BTreeSet};

/// A street's door numbers by postcode, each with what follows its digits.
pub(crate) type Doors<S> = BTreeMap<u32, BTreeSet<(u32, S)>>;

/// The largest door number, so that twice the distance fits.
pub(crate) const MOST_DOOR: u32 = (1 << 30) - 1;

/// How a postcode is written: each `0` stands for a digit.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Pattern {
    text: String,
    /// One more than the highest postcode; 0 for a pack without any.
    pub(crate) end: u32,
}

impl Pattern {
    /// `None` when `text` has more digits than are counted, or another digit
    /// than 0.
    pub(crate) fn of(text: &str) -> Option<Self> {
        let digits = text.chars().filter(|c| *c == '0').count();
        let other = text.chars().any(|c| c.is_numeric() && c != '0');
        if other || digits > 9 || (digits == 0) != text.is_empty() {
            return None;
        }
        let end = (0..digits).fold(1, |end, _| end * 10);
        Some(Self {
            text: text.to_owned(),
            end: if digits == 0 { 0 } else { end },
        })
    }

    pub(crate) fn written(&self, code: u32) -> String {
        let digits = self.text.chars().filter(|c| *c == '0').count();
        let code = format!("{code:0digits$}");
        let mut digits = code.chars();
        self.text
            .chars()
            .map(|c| match c {
                '0' => digits.next().unwrap_or('0'),
                c => c,
            })
            .collect()
    }
}

fn put(out: &mut Vec<u8>, mut n: u32) {
    while n > 0x7f {
        // The low seven bits always fit.
        out.push((n & 0x7f) as u8 | 0x80);
        n >>= 7;
    }
    out.push(n as u8);
}

fn put_codes(
    out: &mut Vec<u8>,
    base: u32,
    codes: impl ExactSizeIterator<Item = u32>,
) -> Option<()> {
    put(out, u32::try_from(codes.len()).ok()?);
    let mut last = base;
    for code in codes {
        put(out, code.checked_sub(last)?);
        last = code;
    }
    Some(())
}

/// Adds an area to the run. `None` when a count does not fit.
pub(crate) fn encode<'a>(
    out: &mut Vec<u8>,
    alone: &BTreeSet<u32>,
    streets: impl Iterator<Item = &'a Doors<u32>> + Clone,
) -> Option<()> {
    let base = streets
        .clone()
        .filter_map(|street| street.keys().next())
        .chain(alone.first())
        .min()
        .copied()
        .unwrap_or(0);
    put(out, base);
    put_codes(out, base, alone.iter().copied())?;
    for street in streets {
        put_codes(out, base, street.keys().copied())?;
        for doors in street.values() {
            put(out, u32::try_from(doors.len()).ok()?);
            let mut last = 0;
            for (door, suffix) in doors {
                let more = u32::from(*suffix != 0);
                put(out, (door - last) << 1 | more);
                if more == 1 {
                    put(out, suffix - 1);
                }
                last = *door;
            }
        }
    }
    Some(())
}

/// One street, read back: each postcode with its doors, a door being its
/// digits and the number of its suffix, if any.
pub(crate) type Read = Vec<(u32, Vec<(u32, Option<u32>)>)>;

/// The run of one area, read from its start.
pub(crate) struct Run<'a> {
    rest: std::slice::Iter<'a, u8>,
    base: u32,
    end: u32,
    suffixes: usize,
}

#[cfg(test)]
thread_local! {
    /// How many streets this thread has read, for the tests of how much
    /// work a question takes.
    pub(crate) static STREETS_READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

const DAMAGED: PackError = PackError::Damaged("a street's numbers do not read");

impl<'a> Run<'a> {
    /// The run in `bytes`, and the postcodes of the area's addresses without
    /// a street. Postcodes are below `end`.
    pub(crate) fn new(
        bytes: &'a [u8],
        end: u32,
        suffixes: usize,
    ) -> Result<(Self, Vec<u32>), PackError> {
        let mut run = Self {
            rest: bytes.iter(),
            base: 0,
            end,
            suffixes,
        };
        run.base = run.number()?;
        let alone = run.codes()?;
        Ok((run, alone))
    }

    pub(crate) fn is_done(&self) -> bool {
        self.rest.as_slice().is_empty()
    }

    fn number(&mut self) -> Result<u32, PackError> {
        let mut n = 0u64;
        for shift in [0, 7, 14, 21, 28] {
            let byte = self.rest.next().ok_or(DAMAGED)?;
            n |= u64::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return u32::try_from(n).map_err(|_| DAMAGED);
            }
        }
        Err(DAMAGED)
    }

    /// A count of things that take a byte each at least, so what is
    /// allocated for them is never more than the file has.
    fn count(&mut self) -> Result<usize, PackError> {
        usize::try_from(self.number()?)
            .ok()
            .filter(|n| *n <= self.rest.as_slice().len())
            .ok_or(DAMAGED)
    }

    fn codes(&mut self) -> Result<Vec<u32>, PackError> {
        let count = self.count()?;
        let mut codes = Vec::with_capacity(count);
        let mut last = self.base;
        for n in 0..count {
            let apart = self.number()?;
            last = last
                .checked_add(apart)
                .filter(|code| *code < self.end && (n == 0 || apart > 0))
                .ok_or(DAMAGED)?;
            codes.push(last);
        }
        Ok(codes)
    }

    pub(crate) fn street(&mut self) -> Result<Read, PackError> {
        #[cfg(test)]
        STREETS_READ.with(|read| read.set(read.get() + 1));
        let codes = self.codes()?;
        let mut street = Vec::with_capacity(codes.len());
        for code in codes {
            let count = self.count()?;
            let mut doors = Vec::with_capacity(count);
            let mut last = 0u32;
            for _ in 0..count {
                let n = self.number()?;
                last = last
                    .checked_add(n >> 1)
                    .filter(|door| *door <= MOST_DOOR)
                    .ok_or(DAMAGED)?;
                let suffix = match n & 1 {
                    0 => None,
                    _ => {
                        let n = self.number()?;
                        if usize::try_from(n).map_or(true, |n| n >= self.suffixes) {
                            return Err(DAMAGED);
                        }
                        Some(n)
                    }
                };
                doors.push((last, suffix));
            }
            street.push((code, doors));
        }
        Ok(street)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One area with one street, whose postcodes are below 100, in a pack
    /// with one suffix.
    fn street(bytes: &[u8]) -> Result<Read, PackError> {
        let (mut run, _) = Run::new(bytes, 100, 1)?;
        run.street()
    }

    #[test]
    fn a_street_is_read_within_its_bounds() {
        // Base 10, none alone; postcodes 10 and 15; doors 1 and 3 A; none.
        let read = street(&[10, 0, 2, 0, 5, 2, 2, 5, 0, 0]);
        assert_eq!(
            read,
            Ok(vec![(10, vec![(1, None), (3, Some(0))]), (15, vec![])])
        );
        for (bytes, what) in [
            (&[10, 0, 1, 90, 0][..], "a postcode above the highest"),
            (&[10, 0, 2, 0, 0, 0, 0], "a postcode twice"),
            (&[10, 0, 1, 0, 1, 3, 1], "a suffix that is not there"),
            (&[10, 0, 1, 0, 1, 3], "it ends early"),
            (&[10, 0, 0x80, 0x80, 0x80, 0x80, 0x80, 0], "six bytes"),
            (&[10, 0, 0xff, 0xff, 0xff, 0xff, 0x7f], "above 32 bits"),
        ] {
            assert_eq!(street(bytes), Err(DAMAGED), "{what}");
        }
        // Two distances that together are more than a door number may be.
        let far = [0xfe, 0xff, 0xff, 0xff, 0x07];
        let twice = [&[10, 0, 1, 0, 2][..], &far, &far].concat();
        assert_eq!(street(&twice), Err(DAMAGED));
    }

    /// Before anything is allocated for it.
    #[test]
    fn a_count_is_never_more_than_the_bytes_left() {
        let counted = |bytes: &[u8]| {
            let (mut run, _) = Run::new(bytes, 100, 1)?;
            run.count()
        };
        assert_eq!(counted(&[10, 0, 2, 0, 0]), Ok(2));
        assert_eq!(counted(&[10, 0, 3, 0, 0]), Err(DAMAGED));
        assert_eq!(
            counted(&[10, 0, 0xff, 0xff, 0xff, 0xff, 0x0f, 0]),
            Err(DAMAGED)
        );
    }
}
