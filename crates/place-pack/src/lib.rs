//! Place packs: the towns, areas and streets of one country, and where its
//! source has them the door numbers and postcodes, in one compact, read-only
//! file, for finding an address step by step on a device without a
//! connection (ADR 0046 §4.5).
//!
//! This crate is the file's format: [`Pack`] reads it and [`write`] makes it.
//! It knows no country. What a town is, how streets are grouped and which
//! words describe them is decided by the program that builds a pack.
//!
//! A pack is untrusted input. [`Pack::read`] checks its size, every count
//! before it allocates, and every reference between its tables, so that a
//! damaged file is one typed error and never a panic.

#![forbid(unsafe_code)]

mod details;
mod format;
mod read;
mod text;

pub use format::{
    write, Draft, DraftArea, DraftDoor, DraftPostcode, DraftStreet, DraftTown, WriteError,
};
pub use read::{
    Area, AreaId, AreaKind, Door, Found, Home, Info, Kind, Pack, PackError, Page, Postcode,
    PostcodesOf, Scope, Street, StreetId, Town, TownId,
};
pub use text::fold;

/// The largest file that is read, in bytes.
pub const MOST_BYTES: usize = 64 * 1024 * 1024;
/// The most rows one question answers, whatever it asks for.
pub const MOST_ROWS: usize = 200;
/// The longest text that is looked for, in characters.
pub const MOST_TEXT: usize = 100;
/// The longest name a pack may hold, in bytes.
pub const MOST_NAME: usize = 200;
