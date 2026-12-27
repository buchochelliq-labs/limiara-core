//! What the app was in the middle of when it ended.
//!
//! Starting a local workspace takes a key, a file and an entry in the list,
//! and deleting a server workspace a file, a key and the session. The phone
//! may end the app between any two of them. An empty file beside the
//! databases, made before the first and removed after the last, says so to
//! the next launch. What it finds unlisted without one is never deleted: it
//! may be the member's only copy.

use std::io::ErrorKind;
use std::path::PathBuf;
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

    /// Server workspaces being deleted. In a directory of their own, which
    /// a phone lets the app write to while it is locked.
    pub(crate) fn wiping(directory: PathBuf) -> Self {
        let suffix = ".wiping";
        Self { directory, suffix }
    }

    fn name(&self, workspace: Uuid) -> String {
        format!("{}{}", workspace.as_hyphenated(), self.suffix)
    }

    fn path(&self, workspace: Uuid) -> PathBuf {
        self.directory.join(self.name(workspace))
    }

    /// Makes what was done to the directory outlast a power cut. Windows
    /// cannot open a directory for that.
    fn flush(&self) -> std::io::Result<()> {
        #[cfg(not(windows))]
        std::fs::File::open(&self.directory)?.sync_all()?;
        Ok(())
    }

    pub(crate) fn begin(&self, workspace: Uuid) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.directory)?;
        let path = self.path(workspace);
        match std::fs::symlink_metadata(&path) {
            Ok(found) if found.is_file() => return self.flush(),
            // A link, say: it goes, and what it points to is not touched.
            Ok(_) => std::fs::remove_file(&path)?,
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        let mut new = std::fs::OpenOptions::new();
        new.write(true).create_new(true).open(&path)?.sync_all()?;
        self.flush()
    }

    /// Without a mark there is nothing to do.
    pub(crate) fn end(&self, workspace: Uuid) -> std::io::Result<()> {
        match std::fs::remove_file(self.path(workspace)) {
            Ok(()) => self.flush(),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
    }

    pub(crate) fn holds(&self, workspace: Uuid) -> std::io::Result<bool> {
        match std::fs::symlink_metadata(self.path(workspace)) {
            Ok(_) => Ok(true),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// The workspaces marked. Only a name spelled as [`begin`](Self::begin)
    /// spells it counts: any other could not be removed by its id.
    ///
    /// A directory that cannot be read counts as one without marks, and the
    /// workspace opens. Refusing would lock the member out, with changes
    /// not sent yet, for as long as the fault lasts, and nothing could then
    /// be signed out either. A wipe begun meanwhile cannot be marked, so it
    /// deletes the session first and needs no mark.
    pub(crate) fn all(&self) -> Vec<Uuid> {
        let entries = match std::fs::read_dir(&self.directory) {
            Ok(entries) => entries,
            Err(error) => {
                if error.kind() != ErrorKind::NotFound {
                    let kind = self.suffix;
                    tracing::warn!(%error, kind, "the marks of unfinished work could not be read");
                }
                return Vec::new();
            }
        };
        entries
            .filter_map(Result::ok)
            .filter_map(|entry| {
                let name = entry.file_name();
                let name = name.to_str()?;
                Uuid::parse_str(name.strip_suffix(self.suffix)?)
                    .ok()
                    .filter(|workspace| self.name(*workspace) == name)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mark_is_made_found_and_removed() {
        let directory = tempfile::tempdir().expect("directory");
        let marks = Unfinished::wiping(directory.path().join("wiping"));
        let id = Uuid::now_v7();
        assert!(marks.all().is_empty());
        marks.end(id).expect("nothing to remove");
        marks.begin(id).expect("made");
        marks.begin(id).expect("made twice");
        assert_eq!(marks.all(), [id]);
        assert!(marks.holds(id).expect("looked for"));
        marks.end(id).expect("removed");
        assert!(!marks.holds(id).expect("looked for"));
    }

    #[test]
    fn only_a_mark_spelled_as_the_app_spells_it_counts() {
        let directory = tempfile::tempdir().expect("directory");
        let marks = Unfinished::wiping(directory.path().to_owned());
        let id = Uuid::now_v7();
        for name in [
            id.as_simple().to_string(),
            id.as_hyphenated().to_string().to_uppercase(),
            id.as_braced().to_string(),
        ] {
            std::fs::write(directory.path().join(format!("{name}.wiping")), "").expect("file");
        }
        assert!(marks.all().is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn a_link_in_a_marks_place_is_not_followed() {
        let directory = tempfile::tempdir().expect("directory");
        let marks = Unfinished::wiping(directory.path().to_owned());
        let id = Uuid::now_v7();
        let target = directory.path().join("target");
        std::os::unix::fs::symlink(&target, marks.path(id)).expect("link");
        assert!(marks.holds(id).expect("looked for"));
        marks.begin(id).expect("made");
        assert!(!target.exists(), "the link was followed");
        let made = std::fs::symlink_metadata(marks.path(id)).expect("mark");
        assert!(made.is_file());
    }
}
