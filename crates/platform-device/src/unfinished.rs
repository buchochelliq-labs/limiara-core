//! What the app was in the middle of when it ended.
//!
//! Starting a local workspace takes a key, a file and an entry in the list,
//! and deleting a server workspace a file, a key and the session. The phone
//! may end the app between any two of them. An empty file beside the
//! databases, made before the first and removed after the last, says so to
//! the next launch. What it finds unlisted without one is never deleted: it
//! may be the member's only copy.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use uuid::Uuid;

/// The marks of one kind in one directory.
pub(crate) struct Unfinished {
    directory: PathBuf,
    suffix: &'static str,
}

impl Unfinished {
    /// Local workspaces being created or restored. One with a mark has never
    /// been open, so it holds nothing of the member's own.
    pub(crate) fn starting(directory: PathBuf) -> Self {
        let suffix = ".starting";
        Self { directory, suffix }
    }

    /// Server workspaces being deleted.
    pub(crate) fn wiping(directory: PathBuf) -> Self {
        let suffix = ".wiping";
        Self { directory, suffix }
    }

    fn path(&self, workspace: Uuid) -> PathBuf {
        let name = format!("{}{}", workspace.as_hyphenated(), self.suffix);
        self.directory.join(name)
    }

    pub(crate) fn begin(&self, workspace: Uuid) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.directory)?;
        std::fs::File::create(self.path(workspace))?.sync_all()
    }

    /// Without a mark there is nothing to do.
    pub(crate) fn end(&self, workspace: Uuid) -> std::io::Result<()> {
        match std::fs::remove_file(self.path(workspace)) {
            Err(error) if error.kind() != ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    }

    pub(crate) fn holds(&self, workspace: Uuid) -> std::io::Result<bool> {
        self.path(workspace).try_exists()
    }

    pub(crate) fn all(&self) -> Vec<Uuid> {
        let Ok(entries) = std::fs::read_dir(&self.directory) else {
            return Vec::new();
        };
        entries
            .filter_map(Result::ok)
            .filter_map(|entry| {
                let name = entry.file_name();
                Uuid::parse_str(name.to_str()?.strip_suffix(self.suffix)?).ok()
            })
            .collect()
    }
}

/// Whether there is no database at `path`: no file, or an empty one with
/// nothing in its write-ahead log. One that cannot be looked at may hold
/// something.
pub(crate) fn no_database(path: &Path) -> bool {
    let mut log = path.as_os_str().to_owned();
    log.push("-wal");
    let empty = |file: &Path| match std::fs::symlink_metadata(file) {
        Ok(found) => found.is_file() && found.len() == 0,
        Err(error) => error.kind() == ErrorKind::NotFound,
    };
    empty(path) && empty(Path::new(&log))
}
