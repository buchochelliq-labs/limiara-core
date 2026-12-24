//! The file port (ADR 0013, ADR 0055 §§2-5): where the sealed files that
//! records hold are kept.
//!
//! A file is a few bytes that never change, in one or two variants, sealed
//! under a random key of its own ([`seal`]). A store behind [`FileStore`]
//! keeps the sealed bytes only: it never sees a key, a record or what a file
//! shows. The first adapter is [`DiskFiles`], a folder beside a workspace's
//! database.
//!
//! Every use of a workspace's files goes through [`FileStore::enter`], which
//! passes the workspace's gate: a wipe and the closing of files when a
//! device locks wait for those inside and keep others out.

mod disk;
mod sealing;

pub use disk::{DiskFiles, FileProtection};
pub use sealing::{open, seal, FileKey, SEALED_OVERHEAD};

use async_trait::async_trait;
use std::collections::HashSet;
use std::sync::{Arc, Mutex, PoisonError};
use uuid::Uuid;

/// Which of a file's stored forms.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileVariant {
    Original,
    /// A small form of it, for lists.
    Preview,
}

impl FileVariant {
    pub const ALL: [Self; 2] = [Self::Original, Self::Preview];

    /// The largest content a store takes, before sealing (ADR 0055 §§3, 10).
    pub const fn max_bytes(self) -> usize {
        match self {
            Self::Original => 2 * 1024 * 1024,
            Self::Preview => 64 * 1024,
        }
    }
}

/// One sealed file: what its seal is bound to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FileName {
    pub workspace: Uuid,
    pub id: Uuid,
    pub variant: FileVariant,
}

/// Why a file could not be kept, read or erased. None names a path, a key
/// or a file.
#[derive(Debug, thiserror::Error)]
pub enum FileError {
    /// The device is locked: nothing is read or written until it unlocks.
    #[error("the workspace files are closed while the device is locked")]
    Locked,
    /// The workspace has no database here, as after a wipe.
    #[error("the workspace is not on this device")]
    NoWorkspace,
    #[error("the file is missing")]
    Missing,
    /// It does not open with its key, under its own name: changed, cut
    /// short, or another file in its place.
    #[error("the file is damaged")]
    Damaged,
    #[error("the file is too large")]
    TooLarge,
    /// The platform could not protect the folder, so nothing goes there.
    #[error("the folder could not be protected")]
    Unprotected,
    /// A link, a folder or something else stands where a file or the
    /// workspace's folder should be.
    #[error("something other than a file is in its place")]
    NotAFile,
    /// A file never changes, so one that is there is never written again.
    #[error("the file is already there")]
    Exists,
    #[error("the system gave no random bytes")]
    NoRandomness,
    #[error("the file could not be read or written")]
    Io(#[from] std::io::Error),
}

impl FileError {
    /// Stable code for API answers and logs.
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Locked => "storage.workspace_locked",
            Self::NoWorkspace => "storage.workspace_missing",
            Self::Missing => "files.missing",
            Self::Damaged => "files.damaged",
            Self::TooLarge => "files.too_large",
            Self::Unprotected => "files.unprotected",
            Self::NotAFile => "files.not_a_file",
            Self::Exists => "files.exists",
            Self::NoRandomness => "files.no_randomness",
            Self::Io(_) => "files.storage_failed",
        }
    }
}

/// Where workspaces' sealed files are kept.
#[async_trait]
pub trait FileStore: Send + Sync {
    /// Passes the workspace's gate, shared with others inside. Entered once
    /// for one file's work, before the database is used, and left before
    /// anything slow: a device that locks waits for it. Never entered again
    /// while inside, which could wait for ever.
    async fn enter(&self, workspace: Uuid) -> Result<Box<dyn EnteredFiles>, FileError>;

    /// The files being written or waiting to be saved, which the sweep
    /// leaves alone.
    fn in_use(&self) -> &FilesInUse;
}

/// One workspace's files, inside its gate until dropped.
#[async_trait]
pub trait EnteredFiles: Send + Sync {
    /// Keeps a sealed variant, durably once this returns.
    async fn put(&self, id: Uuid, variant: FileVariant, sealed: &[u8]) -> Result<(), FileError>;
    async fn get(&self, id: Uuid, variant: FileVariant) -> Result<Vec<u8>, FileError>;
    /// Deletes every variant of a file and what a write cut short left of
    /// it. One that is not there is no error.
    async fn remove(&self, id: Uuid) -> Result<(), FileError>;
    /// The ids of the files here, unfinished ones too, each once. What is
    /// not named as a file of this store is passed over.
    async fn list(&self) -> Result<Vec<Uuid>, FileError>;
}

/// A new random id for a file, which says nothing about when it was made.
pub fn new_file_id() -> Result<Uuid, FileError> {
    let bytes = sealing::random::<16>()?;
    Ok(uuid::Builder::from_random_bytes(bytes).into_uuid())
}

/// The ids of files between their first byte and their row's commit.
#[derive(Debug, Clone, Default)]
pub struct FilesInUse(Arc<Mutex<HashSet<Uuid>>>);

impl FilesInUse {
    /// Notes `id` until the answer is dropped.
    pub fn note(&self, id: Uuid) -> FileNote {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(id);
        FileNote {
            files: self.clone(),
            id,
        }
    }

    pub fn contains(&self, id: Uuid) -> bool {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(&id)
    }
}

/// Keeps a file's id noted ([`FilesInUse::note`]).
#[derive(Debug)]
pub struct FileNote {
    files: FilesInUse,
    id: Uuid,
}

impl Drop for FileNote {
    fn drop(&mut self) {
        self.files
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.id);
    }
}
