//! Sealing a file: AES-256-GCM under a random key of the file's own (ADR
//! 0055 §3).
//!
//! A sealed file is one format byte, the nonce, the ciphertext and the tag.
//! The format, the variant, the workspace's id and the file's id are
//! authenticated with it, so bytes that were changed, cut short or put in
//! another file's place do not open. The nonce is random and fresh for each
//! sealing: a key seals at most a file's two variants, again only if a
//! write failed.

use super::{FileError, FileName, FileVariant};
use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM, NONCE_LEN};
use ring::rand::{SecureRandom, SystemRandom};
use std::fmt;
use zeroize::Zeroize;

const FORMAT: u8 = 1;
const HEADER: usize = 1 + NONCE_LEN;
const TAG: usize = 16;

/// How much larger a sealed file is than its content.
pub const SEALED_OVERHEAD: usize = HEADER + TAG;

/// A file's own 256-bit key. Zeroed when dropped; never printed. It is kept
/// in the workspace's encrypted database and nowhere else.
#[derive(Clone, PartialEq, Eq)]
pub struct FileKey([u8; 32]);

impl FileKey {
    /// A new random key.
    pub fn generate() -> Result<Self, FileError> {
        random().map(Self)
    }

    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    fn cipher(&self) -> Result<LessSafeKey, FileError> {
        UnboundKey::new(&AES_256_GCM, &self.0)
            .map(LessSafeKey::new)
            .map_err(|_| FileError::Damaged)
    }
}

impl Drop for FileKey {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

impl fmt::Debug for FileKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("FileKey(..)")
    }
}

/// Bytes from the system's random number generator.
pub(super) fn random<const N: usize>() -> Result<[u8; N], FileError> {
    let mut bytes = [0_u8; N];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| FileError::NoRandomness)?;
    Ok(bytes)
}

/// What a file's seal is bound to besides its content, of a fixed length.
fn bound_to(name: FileName) -> [u8; 34] {
    let mut bytes = [0_u8; 34];
    bytes[0] = FORMAT;
    bytes[1] = match name.variant {
        FileVariant::Original => 1,
        FileVariant::Preview => 2,
    };
    bytes[2..18].copy_from_slice(name.workspace.as_bytes());
    bytes[18..].copy_from_slice(name.id.as_bytes());
    bytes
}

/// Seals `content` as `name`.
pub fn seal(key: &FileKey, name: FileName, content: &[u8]) -> Result<Vec<u8>, FileError> {
    if content.len() > name.variant.max_bytes() {
        return Err(FileError::TooLarge);
    }
    let nonce = random::<NONCE_LEN>()?;
    // Its full size at once, so growing leaves no copy of the content.
    let mut sealed = Vec::with_capacity(content.len() + SEALED_OVERHEAD);
    sealed.push(FORMAT);
    sealed.extend_from_slice(&nonce);
    sealed.extend_from_slice(content);
    let tag = key
        .cipher()?
        .seal_in_place_separate_tag(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(bound_to(name)),
            &mut sealed[HEADER..],
        )
        .map_err(|_| FileError::TooLarge)?;
    sealed.extend_from_slice(tag.as_ref());
    Ok(sealed)
}

/// The content of `sealed`, if it is `name` sealed with `key` and nothing
/// of it changed.
pub fn open(key: &FileKey, name: FileName, mut sealed: Vec<u8>) -> Result<Vec<u8>, FileError> {
    if sealed.len() < SEALED_OVERHEAD
        || sealed.len() > name.variant.max_bytes() + SEALED_OVERHEAD
        || sealed[0] != FORMAT
    {
        return Err(FileError::Damaged);
    }
    let nonce =
        Nonce::try_assume_unique_for_key(&sealed[1..HEADER]).map_err(|_| FileError::Damaged)?;
    let length = key
        .cipher()?
        .open_in_place(nonce, Aad::from(bound_to(name)), &mut sealed[HEADER..])
        .map_err(|_| FileError::Damaged)?
        .len();
    sealed.drain(..HEADER);
    sealed.truncate(length);
    Ok(sealed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    fn name(variant: FileVariant) -> FileName {
        FileName {
            workspace: Uuid::now_v7(),
            id: Uuid::now_v7(),
            variant,
        }
    }

    fn refused(key: &FileKey, name: FileName, sealed: Vec<u8>) {
        assert!(matches!(open(key, name, sealed), Err(FileError::Damaged)));
    }

    #[test]
    fn a_sealed_file_opens_only_as_itself() {
        let key = FileKey::generate().expect("key");
        let file = name(FileVariant::Original);
        let content = b"what a camera saw".repeat(20);
        let sealed = seal(&key, file, &content).expect("sealed");
        assert_eq!(sealed.len(), content.len() + SEALED_OVERHEAD);
        assert!(!sealed.windows(8).any(|part| content[..8] == *part));
        assert_eq!(open(&key, file, sealed.clone()).expect("opened"), content);

        // Another file's name, another workspace's, the other variant.
        for other in [
            FileName {
                id: Uuid::now_v7(),
                ..file
            },
            FileName {
                workspace: Uuid::now_v7(),
                ..file
            },
            FileName {
                variant: FileVariant::Preview,
                ..file
            },
        ] {
            refused(&key, other, sealed.clone());
        }
        // Another key.
        refused(&FileKey::generate().expect("key"), file, sealed.clone());
        // One bit of any part: the format, the nonce, the content, the tag.
        for at in [0, 1, HEADER - 1, HEADER, 200, sealed.len() - 1] {
            let mut changed = sealed.clone();
            changed[at] ^= 1;
            refused(&key, file, changed);
        }
        // Cut short anywhere, longer, or with parts in another order.
        for length in [0, 1, HEADER, SEALED_OVERHEAD - 1, 100, sealed.len() - 1] {
            refused(&key, file, sealed[..length].to_vec());
        }
        let mut longer = sealed.clone();
        longer.push(0);
        refused(&key, file, longer);
        let mut reordered = sealed.clone();
        reordered[HEADER..HEADER + 64].rotate_left(32);
        refused(&key, file, reordered);
    }

    #[test]
    fn every_sealing_takes_a_new_nonce() {
        let key = FileKey::generate().expect("key");
        let file = name(FileVariant::Preview);
        let first = seal(&key, file, b"same").expect("sealed");
        let second = seal(&key, file, b"same").expect("sealed");
        assert_ne!(first[1..HEADER], second[1..HEADER]);
        assert_ne!(first[HEADER..], second[HEADER..]);
    }

    #[test]
    fn a_file_over_its_variants_limit_is_refused() {
        let key = FileKey::generate().expect("key");
        for variant in FileVariant::ALL {
            let file = name(variant);
            let largest = vec![7; variant.max_bytes()];
            let sealed = seal(&key, file, &largest).expect("sealed");
            assert_eq!(open(&key, file, sealed).expect("opened"), largest);
            assert!(matches!(
                seal(&key, file, &vec![7; variant.max_bytes() + 1]),
                Err(FileError::TooLarge)
            ));
        }
    }

    #[test]
    fn a_file_key_never_prints() {
        let key = FileKey::from_bytes([0xab; 32]);
        assert_eq!(format!("{key:?}"), "FileKey(..)");
    }
}
