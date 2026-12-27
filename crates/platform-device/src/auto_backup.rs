//! Automatic backups of a local workspace to a folder the member chose
//! (ADR 0024, "Export to Files and backup to a folder", "Automatic
//! backups").
//!
//! The controller decides when a backup is due, writes it as a manual
//! backup is written, and chooses which earlier backups to delete. The
//! platform only moves files: [`BackupFolders`] copies a finished backup
//! into the folder, by way of a `.partial` name, and deletes the files it
//! is given. On a phone the folder is a security-scoped bookmark, opaque
//! to everything but the platform.

use async_trait::async_trait;
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// How many backups of a backup set the folder keeps.
pub const KEEP: usize = 5;

/// The longest folder name kept for display, in characters.
const FOLDER_NAME_MAX: usize = 120;

/// The folder automatic backups go to.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupFolder {
    /// What the platform needs to reach the folder again: on iOS, a
    /// security-scoped bookmark. Kept in the keychain list with the
    /// workspace's entry, never shown, never in a backup.
    #[serde(with = "bookmark")]
    pub bookmark: Vec<u8>,
    /// The folder's name, for display only.
    pub name: String,
}

impl std::fmt::Debug for BackupFolder {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("BackupFolder")
            .field("bookmark", &format_args!("<{} bytes>", self.bookmark.len()))
            .field("name", &self.name)
            .finish()
    }
}

impl BackupFolder {
    /// A folder from the platform's picker. Its name is only for display:
    /// control and invisible formatting characters are dropped, and it is
    /// cut to a length a bar can show.
    pub fn new(bookmark: Vec<u8>, name: &str) -> Self {
        let name: String = name
            .chars()
            .filter(|character| !character.is_control() && !crate::app::invisible(*character))
            .take(FOLDER_NAME_MAX)
            .collect();
        let name = name.trim();
        Self {
            bookmark,
            name: if name.is_empty() {
                "Chosen folder".to_owned()
            } else {
                name.to_owned()
            },
        }
    }
}

mod bookmark {
    use base64::engine::general_purpose::STANDARD;
    use base64::Engine;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&STANDARD.encode(bytes))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<u8>, D::Error> {
        let text = String::deserialize(deserializer)?;
        STANDARD.decode(text).map_err(serde::de::Error::custom)
    }
}

/// A workspace's automatic backups, kept with its entry in the list.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutoBackup {
    /// Where backups go. `None` while they are off: the member turned them
    /// off, or the folder stopped working.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<BackupFolder>,
    /// When the last automatic backup was completed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_backup_at: Option<DateTime<Utc>>,
    /// Why the last attempt failed, until one succeeds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<BackupFailure>,
    /// The workspace changed since its last backup, kept across launches:
    /// set when the app shuts down with a change not yet backed up, and
    /// while a backup is on its way to the folder.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pending: bool,
}

impl AutoBackup {
    /// When the last one was made, as of `now`. A date still to come, kept
    /// while the device's clock was ahead, is none.
    pub fn last_backup_by(&self, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
        self.last_backup_at.filter(|at| *at <= now)
    }
}

/// An automatic backup that failed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupFailure {
    pub at: DateTime<Utc>,
    pub problem: BackupProblem,
}

/// Why an automatic backup failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackupProblem {
    /// The folder can no longer be reached: it was deleted or moved, or
    /// its provider signed out. Backups are turned off.
    FolderGone,
    /// The folder refused the write. Backups are turned off.
    FolderRefused,
    /// The workspace has no backup key. One is never made automatically,
    /// since its recovery key would never be shown.
    NoBackupKey,
    /// Anything else, such as a full device or a locked phone. The next
    /// trigger tries again.
    Failed,
}

impl BackupProblem {
    /// The stable code.
    pub fn code(self) -> &'static str {
        match self {
            Self::FolderGone => "backup.folder_gone",
            Self::FolderRefused => "backup.folder_refused",
            Self::NoBackupKey => "backup.no_backup_key",
            Self::Failed => "backup.failed",
        }
    }

    /// Whether it turns automatic backups off.
    pub fn stops(self) -> bool {
        matches!(self, Self::FolderGone | Self::FolderRefused)
    }
}

/// What asks for an automatic backup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackupTrigger {
    /// The member just chose the folder: backed up at once.
    Chosen,
    /// The workspace is closing.
    Closing,
    /// The app went to the background.
    Background,
    /// The workspace changed while it stays open: at most once a day.
    Changed,
    /// Its recovery key was replaced: once, if no backup is known that the
    /// new key opens, whatever became of the last attempt.
    NewKey,
}

/// How long a workspace that stays open and changing waits between backups.
pub const DAILY: Duration = Duration::hours(24);
/// How long a change waits after a failed backup before trying again.
pub const RETRY_AFTER: Duration = Duration::hours(1);

/// Whether `trigger` makes a backup now. `changed` is whether the
/// workspace changed since its last backup; a workspace never backed up
/// counts as changed.
pub fn due(trigger: BackupTrigger, auto: &AutoBackup, changed: bool, now: DateTime<Utc>) -> bool {
    if auto.folder.is_none() {
        return false;
    }
    // Never backed up, or the last attempt failed: what it held is still
    // to be backed up, even after a restart forgot the change.
    let last = auto.last_backup_by(now);
    let changed = changed || auto.pending || last.is_none() || auto.failure.is_some();
    match trigger {
        BackupTrigger::Chosen => true,
        BackupTrigger::Closing | BackupTrigger::Background => changed,
        BackupTrigger::NewKey => last.is_none(),
        BackupTrigger::Changed => {
            changed
                && last.is_none_or(|last| now - last >= DAILY)
                && auto
                    .failure
                    .as_ref()
                    .is_none_or(|failure| failure.at > now || now - failure.at >= RETRY_AFTER)
        }
    }
}

/// An automatic backup's file name, parsed: its set, and the time it was
/// made as written in the name. A manual export's name, without
/// [`crate::backup::AUTOMATIC_PREFIX`], is not one.
fn parse_name(name: &str) -> Option<(&str, &str)> {
    let stem = name
        .strip_prefix(crate::backup::AUTOMATIC_PREFIX)?
        .strip_suffix(&format!(".{}", crate::backup::BACKUP_EXTENSION))?;
    let mut parts = stem.split('-');
    let (Some("backup"), Some(set), Some(key), Some(time), None) = (
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
    ) else {
        return None;
    };
    let time_ok = DateTime::parse_from_str(&format!("{time}+0000"), "%Y%m%dT%H%M%S%3fZ%z").is_ok()
        && time.len() == "20261206T101112123Z".len();
    (crate::backup::valid_set_id(set) && crate::backup::valid_key_id(key) && time_ok)
        .then_some((set, time))
}

/// The files in `names` to delete once `newest` is complete: the backups
/// of `set` beyond the newest [`KEEP`], counting `newest` itself, and
/// partial copies of the set's backups that an earlier write left behind.
/// Nothing when `newest` is not among them, never `newest`, and never a
/// file this device did not name for `set` as an automatic backup: a
/// manual export saved in the folder stays.
///
/// `newest` is always kept, even when backups named later than it are
/// there: the device's clock went back, or another device restored the
/// workspace and backs up to the same folder.
pub fn superseded(names: &[String], set: &str, newest: &str) -> Vec<String> {
    if !names.iter().any(|name| name == newest) {
        return Vec::new();
    }
    let mut others: Vec<(&str, &String)> = names
        .iter()
        .filter(|name| name.as_str() != newest)
        .filter_map(|name| match parse_name(name) {
            Some((name_set, time)) if name_set == set => Some((time, name)),
            _ => None,
        })
        .collect();
    // Newest first; the time is written so that text order is time order.
    others.sort_by(|left, right| right.cmp(left));
    let partials = names.iter().filter(|name| {
        name.strip_suffix(".partial").is_some_and(|backup| {
            backup != newest && parse_name(backup).is_some_and(|(name_set, _)| name_set == set)
        })
    });
    others
        .into_iter()
        .skip(KEEP - 1)
        .map(|(_, name)| name)
        .chain(partials)
        .cloned()
        .collect()
}

/// What the app shows about a workspace's automatic backups.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BackupStatus {
    /// Whether backups go to a folder.
    pub on: bool,
    pub folder_name: Option<String>,
    pub last_backup_at: Option<DateTime<Utc>>,
    pub failure: Option<StatusFailure>,
}

/// A failure as the app shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StatusFailure {
    pub at: DateTime<Utc>,
    pub code: &'static str,
    /// Whether it turned backups off.
    pub stopped: bool,
}

impl From<&AutoBackup> for BackupStatus {
    fn from(auto: &AutoBackup) -> Self {
        Self {
            on: auto.folder.is_some(),
            folder_name: auto.folder.as_ref().map(|folder| folder.name.clone()),
            last_backup_at: auto.last_backup_by(Utc::now()),
            failure: auto.failure.as_ref().map(|failure| StatusFailure {
                at: failure.at,
                code: failure.problem.code(),
                stopped: failure.problem.stops(),
            }),
        }
    }
}

/// Why the platform could not use the folder.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FolderError {
    /// The folder can no longer be reached.
    #[error("the folder can no longer be reached")]
    Gone,
    /// The folder refused the write.
    #[error("the folder refused the write")]
    Refused,
    /// Anything else.
    #[error("the folder could not be written: {0}")]
    Failed(String),
}

impl From<FolderError> for BackupProblem {
    fn from(error: FolderError) -> Self {
        match error {
            FolderError::Gone => Self::FolderGone,
            FolderError::Refused => Self::FolderRefused,
            FolderError::Failed(_) => Self::Failed,
        }
    }
}

/// What a write left in the folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderWrite {
    /// The names of the files in the folder after the write.
    pub names: Vec<String>,
    /// A new bookmark, when the old one still resolved but was stale.
    pub refreshed: Option<Vec<u8>>,
}

/// The platform's side of automatic backups: it only moves files.
#[async_trait]
pub trait BackupFolders: Send + Sync {
    /// Copies `file` into the folder `bookmark` names: first as
    /// `<name>.partial`, then renamed to `name` once complete, so a
    /// provider never uploads half a backup. A partial copy is deleted if
    /// the write fails.
    async fn write(
        &self,
        bookmark: &[u8],
        file: &Path,
        name: &str,
    ) -> Result<FolderWrite, FolderError>;
    /// Deletes the files `names` from the folder; one already gone is not
    /// an error.
    async fn delete(&self, bookmark: &[u8], names: &[String]) -> Result<(), FolderError>;
}

/// A device that cannot write to folders.
pub struct NoBackupFolders;

#[async_trait]
impl BackupFolders for NoBackupFolders {
    async fn write(&self, _: &[u8], _: &Path, _: &str) -> Result<FolderWrite, FolderError> {
        Err(FolderError::Failed(
            "this device cannot back up to a folder".into(),
        ))
    }

    async fn delete(&self, _: &[u8], _: &[String]) -> Result<(), FolderError> {
        Err(FolderError::Failed(
            "this device cannot back up to a folder".into(),
        ))
    }
}

/// Whether `name` is a plain file name in a folder: no separators, not
/// hidden, not `.` or `..`.
pub fn plain_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && !name.contains(['/', '\\', '\0'])
        && name.chars().all(|character| !character.is_control())
}

/// Folders on the device's own file system, named by their path: for
/// tests, and for platforms whose folders need no bookmark. The path is
/// trusted as given, so it must come from the platform's own folder
/// picker, never from a web page.
pub struct DirectoryFolders;

impl DirectoryFolders {
    fn folder(bookmark: &[u8]) -> Result<std::path::PathBuf, FolderError> {
        let path = std::str::from_utf8(bookmark)
            .map(std::path::PathBuf::from)
            .map_err(|_| FolderError::Gone)?;
        if path.is_absolute() && path.is_dir() {
            Ok(path)
        } else {
            Err(FolderError::Gone)
        }
    }

    fn io(error: &std::io::Error) -> FolderError {
        match error.kind() {
            std::io::ErrorKind::NotFound => FolderError::Gone,
            std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::ReadOnlyFilesystem => {
                FolderError::Refused
            }
            kind => FolderError::Failed(kind.to_string()),
        }
    }
}

#[async_trait]
impl BackupFolders for DirectoryFolders {
    async fn write(
        &self,
        bookmark: &[u8],
        file: &Path,
        name: &str,
    ) -> Result<FolderWrite, FolderError> {
        if !plain_name(name) {
            return Err(FolderError::Failed("not a file name".into()));
        }
        let folder = Self::folder(bookmark)?;
        let partial = folder.join(format!("{name}.partial"));
        let copied = std::fs::copy(file, &partial)
            .and_then(|_| platform_storage::sqlite::sync_file(&partial))
            .and_then(|()| std::fs::rename(&partial, folder.join(name)));
        if let Err(error) = copied {
            let _ = std::fs::remove_file(&partial);
            return Err(Self::io(&error));
        }
        let names = std::fs::read_dir(&folder)
            .map_err(|error| Self::io(&error))?
            .filter_map(Result::ok)
            .filter_map(|entry| entry.file_name().into_string().ok())
            .collect();
        Ok(FolderWrite {
            names,
            refreshed: None,
        })
    }

    async fn delete(&self, bookmark: &[u8], names: &[String]) -> Result<(), FolderError> {
        let folder = Self::folder(bookmark)?;
        for name in names.iter().filter(|name| plain_name(name)) {
            match std::fs::remove_file(folder.join(name)) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(Self::io(&error)),
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder() -> AutoBackup {
        AutoBackup {
            folder: Some(BackupFolder::new(b"/folder".to_vec(), "Backups")),
            ..AutoBackup::default()
        }
    }

    fn name(set: &str, time: &str) -> String {
        format!("auto-backup-{set}-0123456789abcdef-{time}.workspace-backup")
    }

    #[test]
    fn a_backup_is_due_when_chosen_closing_or_backgrounded_after_a_change() {
        let now = Utc::now();
        let mut auto = folder();
        // Never backed up: every trigger but a change within the day.
        for trigger in [
            BackupTrigger::Chosen,
            BackupTrigger::Closing,
            BackupTrigger::Background,
            BackupTrigger::Changed,
        ] {
            assert!(due(trigger, &auto, false, now), "{trigger:?}");
        }
        auto.last_backup_at = Some(now - Duration::hours(1));
        assert!(due(BackupTrigger::Chosen, &auto, false, now));
        assert!(!due(BackupTrigger::Closing, &auto, false, now));
        assert!(!due(BackupTrigger::Background, &auto, false, now));
        assert!(due(BackupTrigger::Closing, &auto, true, now));
        assert!(due(BackupTrigger::Background, &auto, true, now));
        // A change kept from an earlier launch counts.
        auto.pending = true;
        assert!(due(BackupTrigger::Closing, &auto, false, now));
        auto.pending = false;
        // At most once a day while it stays open and changing.
        assert!(!due(BackupTrigger::Changed, &auto, true, now));
        auto.last_backup_at = Some(now - DAILY);
        assert!(due(BackupTrigger::Changed, &auto, true, now));
        assert!(!due(BackupTrigger::Changed, &auto, false, now));
        // A date ahead of the clock, kept while the clock was wrong, holds
        // nothing back.
        auto.last_backup_at = Some(now + Duration::days(1500));
        assert!(due(BackupTrigger::Changed, &auto, true, now));
        auto.failure = Some(BackupFailure {
            at: now + Duration::days(1500),
            problem: BackupProblem::Failed,
        });
        assert!(due(BackupTrigger::Changed, &auto, true, now));
        assert_eq!(BackupStatus::from(&auto).last_backup_at, None);
        auto.failure = None;
        // A new recovery key asks for the first one it opens, without
        // waiting out an attempt that failed, and for no other.
        auto.failure = Some(BackupFailure {
            at: now,
            problem: BackupProblem::Failed,
        });
        auto.last_backup_at = None;
        assert!(!due(BackupTrigger::Changed, &auto, true, now));
        assert!(due(BackupTrigger::NewKey, &auto, false, now));
        auto.last_backup_at = Some(now - DAILY);
        assert!(!due(BackupTrigger::NewKey, &auto, true, now));
        // A failed attempt is still to be backed up, change or not.
        auto.last_backup_at = Some(now - Duration::hours(1));
        auto.failure = Some(BackupFailure {
            at: now - Duration::hours(2),
            problem: BackupProblem::Failed,
        });
        assert!(due(BackupTrigger::Closing, &auto, false, now));
        assert!(due(BackupTrigger::Background, &auto, false, now));
        auto.last_backup_at = Some(now - DAILY);
        // A recent failure holds changes back, not closing.
        auto.failure = Some(BackupFailure {
            at: now - Duration::minutes(5),
            problem: BackupProblem::Failed,
        });
        assert!(!due(BackupTrigger::Changed, &auto, true, now));
        assert!(due(BackupTrigger::Closing, &auto, true, now));
        // Off: never.
        auto.folder = None;
        for trigger in [BackupTrigger::Chosen, BackupTrigger::Closing] {
            assert!(!due(trigger, &auto, true, now));
        }
    }

    #[test]
    fn only_this_sets_backups_beyond_the_newest_five_are_deleted() {
        let set = "0a1b2c3d";
        let mut names: Vec<String> = (0..8)
            .map(|second| name(set, &format!("20261206T1011{second:02}000Z")))
            .collect();
        let newest = names[7].clone();
        let stale = format!("{}.partial", name(set, "20200101T000000000Z"));
        names.extend([
            name("ffffffff", "20200101T000000000Z"),
            "notes.txt".to_owned(),
            stale.clone(),
            format!("{}.partial", name("ffffffff", "20200101T000000000Z")),
            name(set, "not-a-time"),
            "auto-backup-0a1b2c3d-0123456789abcdef-20200101T000000000Z.workspace-backup.zip".into(),
            // The member's own exports of this set, older than any: kept.
            "backup-0a1b2c3d-0123456789abcdef-20200101T000000000Z.workspace-backup".into(),
            "backup-0a1b2c3d-0123456789abcdef-20200101T000000000Z.workspace-backup.partial".into(),
            "auto-auto-backup-0a1b2c3d-0123456789abcdef-20200101T000000000Z.workspace-backup"
                .into(),
        ]);
        let mut deleted = superseded(&names, set, &newest);
        deleted.sort();
        assert_eq!(
            deleted,
            [
                stale.clone(),
                name(set, "20261206T101100000Z"),
                name(set, "20261206T101101000Z"),
                name(set, "20261206T101102000Z"),
            ]
        );
        // Nothing until the new one is there.
        assert!(superseded(&names[..7], set, &newest).is_empty());
    }

    #[test]
    fn the_backup_just_written_is_kept_even_when_others_are_named_later() {
        let set = "0a1b2c3d";
        // The clock went back, or another device backs up to the folder.
        let mut names: Vec<String> = (0..6)
            .map(|second| name(set, &format!("20301206T1011{second:02}000Z")))
            .collect();
        let newest = name(set, "20261206T101112123Z");
        names.push(newest.clone());
        let deleted = superseded(&names, set, &newest);
        assert!(!deleted.contains(&newest));
        assert_eq!(deleted.len(), 2, "{deleted:?}");
        assert_eq!(names.len() - deleted.len(), KEEP);
    }

    #[test]
    fn a_folder_name_is_only_for_display_and_the_bookmark_is_never_printed() {
        let folder = BackupFolder::new(vec![1, 2, 3], " Backups\u{202e}\n ");
        assert_eq!(folder.name, "Backups");
        assert_eq!(
            BackupFolder::new(Vec::new(), "\u{200b}").name,
            "Chosen folder"
        );
        assert!(!format!("{folder:?}").contains("[1, 2, 3]"));
        let json = serde_json::to_value(&folder).expect("json");
        assert_eq!(json["bookmark"], "AQID");
        assert_eq!(
            serde_json::from_value::<BackupFolder>(json).expect("read"),
            folder
        );
    }

    #[test]
    fn only_plain_names_reach_a_folder() {
        assert!(plain_name(&name("0a1b2c3d", "20261206T101112123Z")));
        for bad in ["", ".hidden", "../up", "a/b", "a\\b", "a\0b", "a\nb"] {
            assert!(!plain_name(bad), "{bad:?}");
        }
    }
}
