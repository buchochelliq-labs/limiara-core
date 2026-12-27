//! Making an image safe before it is kept (ADR 0055 §6).
//!
//! Every image is hostile until this module made it again:
//!
//! - **A signature** is a PNG the page drew. Its size is read from its
//!   header before anything is allocated, it is decoded under a memory limit
//!   and only its first image, flattened to grey on white, and encoded again.
//!   Nothing of the file itself is kept.
//! - **A photo** is a JPEG the phone's own encoder made from a smaller copy.
//!   It is rewritten without decoding: only the segments that carry the
//!   picture are kept, each is checked against the others and the size
//!   stated, and a plain header is put in front. Whatever else is in the file
//!   (a place, a camera, a colour profile, a thumbnail, a comment, bytes
//!   after the end) is not in the result.

use platform_device::SignatureImages;
use platform_objects::file_fields::{
    PHOTO_BYTES_MAX, PHOTO_EDGE_MAX, PREVIEW_BYTES_MAX, SIGNATURE_BYTES_MAX, SIGNATURE_SIZE_MAX,
};
use platform_objects::{CleanImage, ImageRefused};
use std::io::Cursor;

/// A preview's long edge at most (ADR 0055 §3).
pub const PREVIEW_EDGE_MAX: u32 = 320;

/// The most memory the PNG decoder may take, over what 1200 by 600 pixels of
/// any kind need.
const DECODER_BYTES_MAX: usize = 8 * 1024 * 1024;

/// A pixel at least this dark is part of a mark.
const MARK_LEVEL_MAX: u8 = 160;

/// Makes the signatures the page sends safe, for the controller.
#[derive(Debug, Clone, Copy)]
pub struct Signatures;

impl SignatureImages for Signatures {
    fn clean(&self, image: &[u8]) -> Result<CleanImage, ImageRefused> {
        clean_signature(image)
    }
}

/// A signature the page drew, made again as a grey PNG. One without a mark is
/// refused.
pub fn clean_signature(image: &[u8]) -> Result<CleanImage, ImageRefused> {
    let (grey, size) = grey_levels(image).ok_or(ImageRefused)?;
    if !grey.iter().any(|level| *level <= MARK_LEVEL_MAX) {
        return Err(ImageRefused);
    }
    let mut clean = Vec::new();
    let mut encoder = png::Encoder::new(&mut clean, size.0, size.1);
    encoder.set_color(png::ColorType::Grayscale);
    encoder.set_depth(png::BitDepth::Eight);
    encoder
        .write_header()
        .and_then(|mut writer| {
            writer.write_image_data(&grey)?;
            writer.finish()
        })
        .map_err(|_| ImageRefused)?;
    CleanImage::signature(clean, size)
}

/// A PNG's only picture as grey levels on white, and its size.
fn grey_levels(image: &[u8]) -> Option<(Vec<u8>, (u32, u32))> {
    if image.len() > SIGNATURE_BYTES_MAX {
        return None;
    }
    let limits = png::Limits {
        bytes: DECODER_BYTES_MAX,
    };
    let mut decoder = png::Decoder::new_with_limits(Cursor::new(image), limits);
    decoder.set_ignore_text_chunk(true);
    decoder.set_ignore_iccp_chunk(true);
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    // The size it claims comes first: nothing is allocated for its pixels yet.
    let size = {
        let header = decoder.read_header_info().ok()?;
        (header.width, header.height)
    };
    if !(1..=SIGNATURE_SIZE_MAX.0).contains(&size.0)
        || !(1..=SIGNATURE_SIZE_MAX.1).contains(&size.1)
    {
        return None;
    }
    let mut reader = decoder.read_info().ok()?;
    if reader.info().animation_control().is_some() {
        return None;
    }
    // Four bytes a pixel is the most there can be after the transformations.
    let room = reader
        .output_buffer_size()
        .filter(|room| *room <= DECODER_BYTES_MAX)?;
    let mut pixels = vec![0; room];
    let frame = reader.next_frame(&mut pixels).ok()?;
    if (frame.width, frame.height) != size || frame.bit_depth != png::BitDepth::Eight {
        return None;
    }
    let pixels = pixels.get(..frame.buffer_size())?;
    let grey: Vec<u8> = match frame.color_type {
        png::ColorType::Grayscale => pixels.to_vec(),
        png::ColorType::GrayscaleAlpha => pixels
            .chunks_exact(2)
            .map(|pixel| on_white(pixel[0], pixel[1]))
            .collect(),
        png::ColorType::Rgb => pixels
            .chunks_exact(3)
            .map(|pixel| grey_of(pixel[0], pixel[1], pixel[2]))
            .collect(),
        png::ColorType::Rgba => pixels
            .chunks_exact(4)
            .map(|pixel| on_white(grey_of(pixel[0], pixel[1], pixel[2]), pixel[3]))
            .collect(),
        png::ColorType::Indexed => return None,
    };
    Some((grey, size))
}

/// How bright a colour looks (ITU-R BT.601), in whole numbers.
fn grey_of(red: u8, green: u8, blue: u8) -> u8 {
    let sum = 299 * u32::from(red) + 587 * u32::from(green) + 114 * u32::from(blue);
    u8::try_from((sum + 500) / 1000).unwrap_or(u8::MAX)
}

/// A grey level laid over white paper.
fn on_white(level: u8, opacity: u8) -> u8 {
    let (level, opacity) = (u32::from(level), u32::from(opacity));
    u8::try_from((level * opacity + 255 * (255 - opacity) + 127) / 255).unwrap_or(u8::MAX)
}

/// A photo and its preview as the phone's encoder made them, of the size it
/// states, with nothing left in them but the pictures.
pub fn clean_photo(
    jpeg: &[u8],
    preview: &[u8],
    size: (u32, u32),
) -> Result<CleanImage, ImageRefused> {
    if jpeg.len() > PHOTO_BYTES_MAX || preview.len() > PREVIEW_BYTES_MAX {
        return Err(ImageRefused);
    }
    let (photo, real) = rewrite_jpeg(jpeg).ok_or(ImageRefused)?;
    let (preview, small) = rewrite_jpeg(preview).ok_or(ImageRefused)?;
    if real != size
        || real.0.max(real.1) > PHOTO_EDGE_MAX
        || small.0.max(small.1) > PREVIEW_EDGE_MAX
    {
        return Err(ImageRefused);
    }
    CleanImage::photo(photo, preview, size)
}

/// The header every photo gets in place of its own: JFIF 1.1, no density and
/// no thumbnail, after the start marker.
const JPEG_START: [u8; 20] = [
    0xFF, 0xD8, 0xFF, 0xE0, 0, 16, b'J', b'F', b'I', b'F', 0, 1, 1, 0, 0, 1, 0, 1, 0, 0,
];

/// One part of the picture (brightness or a colour) as the frame has it.
struct Component {
    id: u8,
    /// Its table of quantities, which may come after the frame.
    quantities: u8,
    scanned: bool,
}

/// What a JPEG's segments said so far, each checked against it.
#[derive(Default)]
struct Picture {
    size: Option<(u32, u32)>,
    components: Vec<Component>,
    /// The tables there are: of quantities, and of codes for the average
    /// (0) and the detail (1) of a block.
    quantities: [bool; 4],
    codes: [[bool; 2]; 2],
    restarts: bool,
}

/// A JPEG with its picture's own segments and nothing else, and its size, or
/// `None` for anything but one ordinary (baseline) picture. Nothing is
/// decoded, and the result is never longer than what went in by more than
/// the plain header.
fn rewrite_jpeg(jpeg: &[u8]) -> Option<(Vec<u8>, (u32, u32))> {
    let mut rest = jpeg.strip_prefix(&[0xFF, 0xD8])?;
    let mut clean = Vec::with_capacity(jpeg.len() + JPEG_START.len());
    clean.extend_from_slice(&JPEG_START);
    let mut picture = Picture::default();
    loop {
        let [0xFF, marker, after @ ..] = rest else {
            return None;
        };
        let marker = *marker;
        if marker == 0xD9 {
            let whole = picture.components.iter().all(|part| part.scanned);
            let size = picture.size.filter(|_| whole && after.is_empty())?;
            clean.extend_from_slice(&[0xFF, 0xD9]);
            return Some((clean, size));
        }
        let length = usize::from(u16::from_be_bytes([*after.first()?, *after.get(1)?]));
        let body = after.get(2..length)?;
        let next = after.get(length..)?;
        let keep = match marker {
            0xDB => picture.quantities(body)?,
            0xC4 => picture.codes(body)?,
            0xC0 => picture.frame(body)?,
            0xDD => picture.restart(body)?,
            0xDA => picture.scan(body)?,
            // Other kinds of picture, one inside another, and a height told
            // later: refused, since leaving them out would change it.
            0x00 | 0x01 | 0xC1..=0xCF | 0xD0..=0xD8 | 0xDC | 0xDE | 0xDF | 0xFF => return None,
            // Everything else says something about the picture, or nothing.
            _ => false,
        };
        if keep {
            clean.extend_from_slice(rest.get(..2 + length)?);
        }
        rest = next;
        if marker == 0xDA {
            let end = coded_length(rest, picture.restarts)?;
            clean.extend_from_slice(rest.get(..end)?);
            rest = rest.get(end..)?;
        }
    }
}

/// How long a scan's coded data is, up to the marker that ends it. Its only
/// markers are the announced restarts, in their order.
fn coded_length(data: &[u8], restarts: bool) -> Option<usize> {
    let mut at = 0;
    let mut restart = 0;
    loop {
        at += data.get(at..)?.iter().position(|byte| *byte == 0xFF)?;
        match *data.get(at + 1)? {
            0x00 => {}
            marker @ 0xD0..=0xD7 => {
                if !restarts || marker != 0xD0 + restart {
                    return None;
                }
                restart = (restart + 1) % 8;
            }
            _ => return (at > 0).then_some(at),
        }
        at += 2;
    }
}

impl Picture {
    /// Each step answers whether the segment is kept, or `None` when the
    /// file is refused.
    fn quantities(&mut self, mut body: &[u8]) -> Option<bool> {
        if body.is_empty() {
            return None;
        }
        while let Some((name, tables)) = body.split_first() {
            // A name over 3 is of 16 bits, which a baseline picture has not.
            let known = self.quantities.get_mut(usize::from(*name))?;
            if tables.get(..64)?.contains(&0) {
                return None;
            }
            *known = true;
            body = tables.get(64..)?;
        }
        Some(true)
    }

    fn codes(&mut self, mut body: &[u8]) -> Option<bool> {
        if body.is_empty() {
            return None;
        }
        while let Some((name, tables)) = body.split_first() {
            let detail = usize::from(name >> 4);
            let known = self
                .codes
                .get_mut(detail)?
                .get_mut(usize::from(name & 0x0F))?;
            let counts = tables.get(..16)?;
            // Codes of each length use up what the shorter ones left.
            let mut left: u32 = 1;
            for count in counts {
                left = (left * 2).checked_sub(u32::from(*count))?;
            }
            let values = counts
                .iter()
                .map(|count| usize::from(*count))
                .sum::<usize>();
            // A block has 12 kinds of average and 162 of detail.
            if values == 0 || values > [12, 162][detail] {
                return None;
            }
            *known = true;
            body = tables.get(16 + values..)?;
        }
        Some(true)
    }

    fn frame(&mut self, body: &[u8]) -> Option<bool> {
        let [8, high, higher, wide, wider, count, parts @ ..] = body else {
            return None;
        };
        let height = u32::from(u16::from_be_bytes([*high, *higher]));
        let width = u32::from(u16::from_be_bytes([*wide, *wider]));
        let count = usize::from(*count);
        if self.size.is_some()
            || width == 0
            || height == 0
            || !matches!(count, 1 | 3)
            || parts.len() != count * 3
        {
            return None;
        }
        let mut blocks = 0;
        for part in parts.chunks_exact(3) {
            let (across, down) = (part[1] >> 4, part[1] & 0x0F);
            let again = self.components.iter().any(|other| other.id == part[0]);
            if again || !(1..=4).contains(&across) || !(1..=4).contains(&down) {
                return None;
            }
            blocks += across * down;
            self.components.push(Component {
                id: part[0],
                quantities: part[2],
                scanned: false,
            });
        }
        if blocks > 10 && count > 1 {
            return None;
        }
        self.size = Some((width, height));
        Some(true)
    }

    fn restart(&mut self, body: &[u8]) -> Option<bool> {
        let [high, low] = body else {
            return None;
        };
        self.restarts = (*high, *low) != (0, 0);
        Some(true)
    }

    /// Each part is scanned once, whole.
    fn scan(&mut self, body: &[u8]) -> Option<bool> {
        let (count, body) = body.split_first()?;
        let (parts, [0, 63, 0]) = body.split_at_checked(usize::from(*count) * 2)? else {
            return None;
        };
        if parts.is_empty() {
            return None;
        }
        for part in parts.chunks_exact(2) {
            let component = self
                .components
                .iter_mut()
                .find(|component| component.id == part[0] && !component.scanned)?;
            component.scanned = true;
            self.quantities
                .get(usize::from(component.quantities))
                .filter(|there| **there)?;
            for (detail, name) in [part[1] >> 4, part[1] & 0x0F].into_iter().enumerate() {
                self.codes[detail]
                    .get(usize::from(name))
                    .filter(|there| **there)?;
            }
        }
        Some(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 48 by 32, from an ordinary encoder, with restart markers, a place and
    /// a camera, a colour profile, a description and a comment.
    const PHOTO: &[u8] = include_bytes!("../tests/images/photo.jpg");
    const PROGRESSIVE: &[u8] = include_bytes!("../tests/images/progressive.jpg");
    const SIZE: (u32, u32) = (48, 32);

    /// Each segment's marker and where it starts and ends, up to the scan.
    fn segments(jpeg: &[u8]) -> Vec<(u8, usize, usize)> {
        let mut at = 2;
        let mut found = Vec::new();
        loop {
            assert_eq!(jpeg[at], 0xFF);
            let length = usize::from(u16::from_be_bytes([jpeg[at + 2], jpeg[at + 3]]));
            found.push((jpeg[at + 1], at, at + 2 + length));
            at += 2 + length;
            if jpeg[found[found.len() - 1].1 + 1] == 0xDA {
                return found;
            }
        }
    }

    fn segment(jpeg: &[u8], marker: u8) -> (usize, usize) {
        let found = segments(jpeg);
        let (_, start, end) = found
            .iter()
            .find(|(of, ..)| *of == marker)
            .expect("segment");
        (*start, *end)
    }

    fn with(jpeg: &[u8], at: usize, bytes: &[u8]) -> Vec<u8> {
        [&jpeg[..at], bytes, &jpeg[at..]].concat()
    }

    fn changed(jpeg: &[u8], at: usize, byte: u8) -> Vec<u8> {
        let mut jpeg = jpeg.to_vec();
        assert_ne!(jpeg[at], byte, "it changes something");
        jpeg[at] = byte;
        jpeg
    }

    fn holds(bytes: &[u8], text: &[u8]) -> bool {
        bytes.windows(text.len()).any(|window| window == text)
    }

    #[test]
    fn a_photo_keeps_its_picture_and_loses_everything_else() {
        for secret in [
            &b"SecretCamera"[..],
            b"secret comment",
            b"secret xmp",
            b"ICC_PROFILE",
        ] {
            assert!(holds(PHOTO, secret), "the sample has it");
        }
        let (clean, size) = rewrite_jpeg(PHOTO).expect("clean");
        assert_eq!(size, SIZE);
        for secret in [
            &b"SecretCamera"[..],
            b"secret",
            b"ICC_PROFILE",
            b"Exif",
            b"xmpmeta",
        ] {
            assert!(!holds(&clean, secret));
        }
        let kept: Vec<u8> = segments(&clean)
            .iter()
            .map(|(marker, ..)| *marker)
            .collect();
        assert_eq!(kept[0], 0xE0, "one plain header");
        assert!(
            kept[1..]
                .iter()
                .all(|marker| [0xDB, 0xC0, 0xC4, 0xDD, 0xDA].contains(marker)),
            "{kept:x?}"
        );
        // The picture itself is the same, byte for byte.
        let picture = |jpeg: &[u8]| jpeg[segment(jpeg, 0xDA).0..].to_vec();
        assert!(picture(&clean) == picture(PHOTO));
        assert!(rewrite_jpeg(&clean).expect("again").0 == clean);
        assert!(clean_photo(PHOTO, PHOTO, SIZE).is_ok());
    }

    #[test]
    fn segments_nobody_knows_are_left_out() {
        let (clean, _) = rewrite_jpeg(PHOTO).expect("clean");
        for marker in [0xE0, 0xE1, 0xEE, 0xEF, 0xFE, 0xF0, 0xFD, 0x02, 0xBF] {
            for at in [2, segment(PHOTO, 0xDA).0] {
                let hostile = with(PHOTO, at, &[0xFF, marker, 0, 6, b'e', b'v', b'i', b'l']);
                assert!(
                    rewrite_jpeg(&hostile).expect("clean").0 == clean,
                    "{marker:x}"
                );
            }
        }
    }

    #[test]
    fn bytes_after_the_end_are_refused() {
        for after in [&b"\0"[..], b"PK\x03\x04", b"\xFF\xD9", PHOTO] {
            let hostile = [PHOTO, after].concat();
            assert!(rewrite_jpeg(&hostile).is_none());
        }
    }

    #[test]
    fn a_false_size_is_refused() {
        for size in [(32, 48), (48, 33), (47, 32), (0, 32), (4096, 32)] {
            assert!(clean_photo(PHOTO, PHOTO, size).is_err(), "{size:?}");
        }
        let frame = segment(PHOTO, 0xC0).0;
        // Height, then width, in the frame itself.
        for (at, bytes) in [(5, [0, 0]), (7, [0, 0]), (5, [0xFF, 0xFF]), (7, [0x10, 0])] {
            let mut hostile = PHOTO.to_vec();
            hostile[frame + at..frame + at + 2].copy_from_slice(&bytes);
            assert!(clean_photo(&hostile, PHOTO, SIZE).is_err());
            assert!(clean_photo(PHOTO, &hostile, SIZE).is_err(), "nor a preview");
        }
        // A preview larger than one is.
        let mut large = PHOTO.to_vec();
        large[frame + 7..frame + 9].copy_from_slice(&321u16.to_be_bytes());
        assert!(rewrite_jpeg(&large).is_some(), "it is a picture");
        assert!(clean_photo(PHOTO, &large, SIZE).is_err());
        assert!(clean_photo(&large, PHOTO, (321, 32)).is_ok());
    }

    #[test]
    fn anything_cut_short_is_refused() {
        for length in 0..PHOTO.len() {
            assert!(rewrite_jpeg(&PHOTO[..length]).is_none(), "{length}");
        }
    }

    #[test]
    fn frames_tables_and_scans_that_do_not_fit_are_refused() {
        assert!(rewrite_jpeg(PROGRESSIVE).is_none(), "one kind of frame");
        let (frame, frame_end) = segment(PHOTO, 0xC0);
        let (scan, scan_end) = segment(PHOTO, 0xDA);
        let (tables, tables_end) = segment(PHOTO, 0xDB);
        let (codes, codes_end) = segment(PHOTO, 0xC4);
        let (restart, _) = segment(PHOTO, 0xDD);
        for (name, hostile) in [
            ("nothing", Vec::new()),
            ("not a jpeg", b"<svg onload='x()'/>".to_vec()),
            ("precision", changed(PHOTO, frame + 4, 12)),
            ("components", changed(PHOTO, frame + 9, 4)),
            ("sampling", changed(PHOTO, frame + 11, 0)),
            ("a table that is not there", changed(PHOTO, frame + 12, 3)),
            ("the frame's length", changed(PHOTO, frame + 3, 255)),
            ("two frames", with(PHOTO, frame, &PHOTO[frame..frame_end])),
            ("no frame", [&PHOTO[..frame], &PHOTO[frame_end..]].concat()),
            ("a short length", changed(PHOTO, codes + 3, 1)),
            ("a table's number", changed(PHOTO, tables + 4, 7)),
            ("sixteen bits", changed(PHOTO, tables + 4, 0x10)),
            (
                "no tables",
                [&PHOTO[..tables], &PHOTO[tables_end..]].concat(),
            ),
            ("too many codes", changed(PHOTO, codes + 5, 200)),
            ("codes that overlap", changed(PHOTO, codes + 5, 3)),
            ("no codes", [&PHOTO[..codes], &PHOTO[codes_end..]].concat()),
            ("a scan of another part", changed(PHOTO, scan + 5, 9)),
            ("codes not there", changed(PHOTO, scan + 6, 0x33)),
            ("a partial scan", changed(PHOTO, scan_end - 2, 5)),
            (
                "restarts nobody announced",
                [&PHOTO[..restart], &PHOTO[restart + 6..]].concat(),
            ),
            ("another picture inside", with(PHOTO, 2, &[0xFF, 0xD8])),
            (
                "a height that comes later",
                with(PHOTO, scan, &[0xFF, 0xDC, 0, 4, 0, 32]),
            ),
            (
                "arithmetic coding",
                with(PHOTO, scan, &[0xFF, 0xCC, 0, 4, 0, 0]),
            ),
            (
                "a second scan of the same part",
                [&PHOTO[..PHOTO.len() - 2], &PHOTO[scan..]].concat(),
            ),
        ] {
            assert!(rewrite_jpeg(&hostile).is_none(), "{name}");
        }
        // A picture with a part that no scan holds: brightness alone.
        let one_part = [
            &[0xFF, 0xDA, 0, 8, 1][..],
            &PHOTO[scan + 5..scan + 7],
            &[0, 63, 0],
        ]
        .concat();
        let partial = [&PHOTO[..scan], &one_part, &PHOTO[scan_end..]].concat();
        assert!(rewrite_jpeg(&partial).is_none(), "parts left out");
        // A restart out of its order.
        let first = scan_end
            + PHOTO[scan_end..]
                .windows(2)
                .position(|pair| pair == [0xFF, 0xD0])
                .expect("restart");
        assert!(rewrite_jpeg(&changed(PHOTO, first + 1, 0xD5)).is_none());
    }

    /// 12 kinds of average and 162 of detail, and not one more.
    #[test]
    fn a_table_has_no_more_codes_than_a_block_has_kinds() {
        let table = |name: u8, values: u8| {
            let mut body = vec![name];
            // All of them of 8 bits, which 255 would fit in.
            body.extend((1..=16).map(|length| if length == 8 { values } else { 0 }));
            body.extend(vec![1; usize::from(values)]);
            body
        };
        for (name, most) in [(0x00, 12), (0x10, 162)] {
            assert_eq!(Picture::default().codes(&table(name, most)), Some(true));
            assert_eq!(Picture::default().codes(&table(name, most + 1)), None);
        }
    }

    #[test]
    fn a_photo_over_the_limits_is_refused_and_no_change_of_a_byte_is_a_fault() {
        let large = [PHOTO, &vec![0; PHOTO_BYTES_MAX]].concat();
        assert!(clean_photo(&large, PHOTO, SIZE).is_err());
        // Whatever one byte becomes, it is answered, and a result is never
        // more than what went in and a header.
        for at in 0..PHOTO.len() {
            for byte in [0, 1, 0x7F, 0xD9, 0xFF] {
                let mut hostile = PHOTO.to_vec();
                hostile[at] = byte;
                if let Some((clean, _)) = rewrite_jpeg(&hostile) {
                    assert!(clean.len() <= PHOTO.len() + 18);
                }
            }
        }
    }

    fn png(size: (u32, u32), color: png::ColorType, pixels: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, size.0, size.1);
        encoder.set_color(color);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().expect("header");
        writer.write_image_data(pixels).expect("pixels");
        writer.finish().expect("end");
        out
    }

    /// A chunk as a file holds it, with its checksum.
    fn chunk(name: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&u32::try_from(data.len()).expect("length").to_be_bytes());
        out.extend_from_slice(name);
        out.extend_from_slice(data);
        let mut crc = !0u32;
        for byte in name.iter().chain(data) {
            crc ^= u32::from(*byte);
            for _ in 0..8 {
                crc = (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg());
            }
        }
        out.extend_from_slice(&(!crc).to_be_bytes());
        out
    }

    fn pixels(image: &CleanImage) -> (Vec<u8>, png::OutputInfo) {
        let mut reader = png::Decoder::new(Cursor::new(image.original()))
            .read_info()
            .expect("png");
        let mut out = vec![0; reader.output_buffer_size().expect("size")];
        let info = reader.next_frame(&mut out).expect("frame");
        out.truncate(info.buffer_size());
        (out, info)
    }

    /// Black where it is drawn, clear elsewhere, as a canvas gives it.
    fn drawn() -> Vec<u8> {
        let mark = [0, 0, 0, 255, 0, 0, 0, 0, 255, 0, 0, 128, 255, 255, 255, 255];
        png((2, 2), png::ColorType::Rgba, &mark)
    }

    #[test]
    fn a_signature_is_made_again_in_grey_on_white() {
        let clean = clean_signature(&drawn()).expect("clean");
        let (grey, info) = pixels(&clean);
        assert_eq!(info.color_type, png::ColorType::Grayscale);
        assert_eq!((info.width, info.height), (2, 2));
        assert_eq!((grey[0], grey[1], grey[3]), (0, 255, 255));
        assert!((150..200).contains(&grey[2]), "half of a red: {}", grey[2]);
        for (color, mark) in [
            (png::ColorType::Grayscale, vec![0, 255]),
            (png::ColorType::GrayscaleAlpha, vec![0, 255, 0, 0]),
            (png::ColorType::Rgb, vec![0, 0, 0, 255, 255, 255]),
        ] {
            let clean = clean_signature(&png((2, 1), color, &mark)).expect("clean");
            assert_eq!(pixels(&clean).0, [0, 255]);
        }
    }

    #[test]
    fn nothing_of_the_file_a_signature_came_in_is_kept() {
        let mut hostile = drawn();
        let text = [
            chunk(b"tEXt", b"Comment\0secret"),
            chunk(b"eXIf", b"MM\0*secret"),
            chunk(b"zzZz", b"secret"),
        ]
        .concat();
        hostile.splice(33..33, text);
        hostile.extend_from_slice(b"PK secret");
        let clean = clean_signature(&hostile).expect("clean");
        assert!(!holds(clean.original(), b"secret"));
        assert_eq!(
            clean.original(),
            clean_signature(&drawn()).expect("clean").original()
        );
    }

    #[test]
    fn hostile_signatures_are_refused_before_they_cost_anything() {
        let good = drawn();
        // 1200 by 600 is the most, whatever the header says is inside.
        let claims = |width: u32, height: u32| {
            let mut header = Vec::new();
            header.extend_from_slice(&width.to_be_bytes());
            header.extend_from_slice(&height.to_be_bytes());
            header.extend_from_slice(&[8, 6, 0, 0, 0]);
            [&good[..8], &chunk(b"IHDR", &header), &good[33..]].concat()
        };
        assert!(
            clean_signature(&claims(2, 2)).is_ok(),
            "the claim is well made"
        );
        let mut bad_checksum = good.clone();
        bad_checksum[29] ^= 1;
        let white = png((2, 1), png::ColorType::Grayscale, &[255, 255]);
        let clear = png((1, 1), png::ColorType::Rgba, &[0, 0, 0, 0]);
        for (name, hostile) in [
            ("nothing", Vec::new()),
            ("no png", b"<svg onload='x()'/>".to_vec()),
            ("only a header", good[..33].to_vec()),
            ("cut short", good[..good.len() - 20].to_vec()),
            ("wide", claims(1201, 1)),
            ("high", claims(1, 601)),
            ("huge", claims(0x7FFF_FFFF, 0x7FFF_FFFF)),
            ("none", claims(0, 0)),
            ("more than is there", claims(1200, 600)),
            ("a false checksum", bad_checksum),
            (
                "many bytes",
                [&good[..], &vec![0; SIGNATURE_BYTES_MAX]].concat(),
            ),
            ("a photo", PHOTO.to_vec()),
            ("no mark", white),
            ("nothing drawn", clear),
        ] {
            assert!(clean_signature(&hostile).is_err(), "{name}");
        }
        // Several pictures in one: none of them is a signature.
        let mut moving = good.clone();
        moving.splice(33..33, chunk(b"acTL", &[0, 0, 0, 2, 0, 0, 0, 0]));
        assert!(clean_signature(&moving).is_err());
        let full = png(
            (1200, 600),
            png::ColorType::Rgba,
            &[0; 1200 * 600 * 4]
                .iter()
                .enumerate()
                .map(|(at, _)| if at % 4 == 3 && at < 4000 { 255 } else { 0 })
                .collect::<Vec<u8>>(),
        );
        assert!(clean_signature(&full).is_ok(), "the largest there is");
    }
}
