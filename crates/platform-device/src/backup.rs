//! Backups and readable exports of local workspaces (ADR 0024, "Export to
//! Files and backup to a folder").
//!
//! A backup is the workspace's file copied under a backup key that is
//! derived from a recovery key. The member sees the recovery key once; the
//! device keeps only the derived key, in the keychain
//! ([`BackupKeyStore`]). A readable export is a zip of CSV files, one per
//! object, with the objects' definitions.

use async_trait::async_trait;
use chrono::{DateTime, Datelike, Timelike, Utc};
use platform_storage::keys::{DatabaseKey, KeyError};
use ring::hkdf;
use ring::rand::{SecureRandom, SystemRandom};
use std::collections::HashMap;
use std::io::Write;
use std::sync::{Arc, Mutex};
use uuid::Uuid;

/// Crockford's base32 alphabet: no I, L, O or U.
const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
/// A recovery key's random bits, in bytes: 160 bits.
const RECOVERY_BYTES: usize = 20;
/// A recovery key as written, in characters, without separators.
const RECOVERY_CHARACTERS: usize = 32;
/// The extension of a backup file.
pub const BACKUP_EXTENSION: &str = "workspace-backup";
/// The format the backup manifest holds.
pub const BACKUP_FORMAT: u32 = 1;

/// The key the member writes down: 160 random bits, shown as eight groups
/// of four characters. Never stored on the device.
pub struct RecoveryKey([u8; RECOVERY_BYTES]);

impl RecoveryKey {
    /// A new recovery key from the operating system's random source.
    pub fn generate() -> Result<Self, KeyError> {
        let mut bytes = [0_u8; RECOVERY_BYTES];
        SystemRandom::new()
            .fill(&mut bytes)
            .map_err(|_| KeyError::Unavailable)?;
        Ok(Self(bytes))
    }

    /// Reads a recovery key as the member typed it: any case, with or
    /// without spaces and hyphens, and with O for 0 and I or L for 1, as
    /// Crockford's base32 allows. `None` if it is not one.
    pub fn parse(text: &str) -> Option<Self> {
        let mut bits: u64 = 0;
        let mut held = 0_u32;
        let mut bytes = [0_u8; RECOVERY_BYTES];
        let mut written = 0;
        let mut characters = 0;
        for character in text.chars() {
            if character == '-' || character.is_whitespace() {
                continue;
            }
            let value = match character.to_ascii_uppercase() {
                'O' => 0,
                'I' | 'L' => 1,
                other => ALPHABET
                    .iter()
                    .position(|&known| char::from(known) == other)? as u64,
            };
            characters += 1;
            if characters > RECOVERY_CHARACTERS {
                return None;
            }
            bits = (bits << 5) | value;
            held += 5;
            if held >= 8 {
                held -= 8;
                bytes[written] = (bits >> held) as u8;
                written += 1;
                bits &= (1 << held) - 1;
            }
        }
        (characters == RECOVERY_CHARACTERS).then_some(Self(bytes))
    }

    /// The key as the member sees it: `XXXX-XXXX-…`, eight groups.
    pub fn display(&self) -> String {
        let mut text = String::with_capacity(RECOVERY_CHARACTERS + 7);
        let mut bits: u64 = 0;
        let mut held = 0_u32;
        let mut written = 0;
        for byte in self.0 {
            bits = (bits << 8) | u64::from(byte);
            held += 8;
            while held >= 5 {
                held -= 5;
                if written > 0 && written % 4 == 0 {
                    text.push('-');
                }
                text.push(char::from(ALPHABET[((bits >> held) & 31) as usize]));
                written += 1;
            }
            bits &= (1 << held) - 1;
        }
        text
    }

    /// The backup key this recovery key stands for.
    pub fn backup_key(&self) -> Result<BackupKey, KeyError> {
        let salt = hkdf::Salt::new(hkdf::HKDF_SHA256, b"workspace-backup.v1");
        let prk = salt.extract(&self.0);
        let mut key = [0_u8; 32];
        prk.expand(&[b"key"], Length(32))
            .and_then(|okm| okm.fill(&mut key))
            .map_err(|_| KeyError::Unavailable)?;
        let mut id = [0_u8; 8];
        prk.expand(&[b"id"], Length(8))
            .and_then(|okm| okm.fill(&mut id))
            .map_err(|_| KeyError::Unavailable)?;
        let backup = BackupKey {
            id: id.iter().map(|byte| format!("{byte:02x}")).collect(),
            key: DatabaseKey::from_bytes(key),
        };
        key.fill(0);
        Ok(backup)
    }
}

impl Drop for RecoveryKey {
    fn drop(&mut self) {
        self.0.fill(0);
    }
}

impl std::fmt::Debug for RecoveryKey {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("RecoveryKey(..)")
    }
}

struct Length(usize);

impl hkdf::KeyType for Length {
    fn len(&self) -> usize {
        self.0
    }
}

/// A backup key: what encrypts a workspace's backups, and its id, which
/// the backup's file name carries so a device holding the key finds it.
#[derive(Clone, Debug)]
pub struct BackupKey {
    /// 16 lowercase hexadecimal digits, derived from the recovery key.
    pub id: String,
    pub key: DatabaseKey,
}

/// A workspace's backup key as the device keeps it, with the random id of
/// the workspace's backup set.
#[derive(Clone, Debug)]
pub struct StoredBackupKey {
    pub key: BackupKey,
    /// Eight lowercase hexadecimal digits, the same for every backup of
    /// the workspace made under this key.
    pub set_id: String,
}

impl StoredBackupKey {
    /// A new backup set for `key`.
    pub fn new(key: BackupKey) -> Result<Self, KeyError> {
        let mut set = [0_u8; 4];
        SystemRandom::new()
            .fill(&mut set)
            .map_err(|_| KeyError::Unavailable)?;
        Ok(Self {
            key,
            set_id: set.iter().map(|byte| format!("{byte:02x}")).collect(),
        })
    }
}

/// Where the device keeps local workspaces' backup keys: in the keychain,
/// apart from the workspaces' own keys, which never leave the device.
#[async_trait]
pub trait BackupKeyStore: Send + Sync {
    /// The workspace's backup key, if it was ever backed up.
    async fn get(&self, workspace: Uuid) -> Result<Option<StoredBackupKey>, KeyError>;
    /// Keeps the workspace's backup key, replacing the one it had.
    async fn put(&self, workspace: Uuid, key: &StoredBackupKey) -> Result<(), KeyError>;
    /// The backup key with the id `key_id`, whichever workspace it was
    /// made for, so a backup restores without its recovery key.
    async fn find(&self, key_id: &str) -> Result<Option<DatabaseKey>, KeyError>;
    /// Forgets the workspace's backup key, as part of deleting it.
    async fn forget(&self, workspace: Uuid) -> Result<(), KeyError>;
    /// The store the member's other devices share, where the device has
    /// one (ADR 0024, "Keys").
    fn shared(&self) -> Option<Arc<dyn SharedBackupKeys>> {
        None
    }
}

/// Backup keys kept where the member's other devices find them: iCloud
/// Keychain on Apple devices (ADR 0024, "Keys"). Only a backup key is kept
/// there, under its id: never a recovery key, and never a workspace file's
/// own key.
#[async_trait]
pub trait SharedBackupKeys: Send + Sync {
    /// Keeps `key` under its id, replacing what was there.
    async fn put(&self, key: &BackupKey) -> Result<(), KeyError>;
    /// The key with the id `key_id`, kept by this device or another.
    async fn find(&self, key_id: &str) -> Result<Option<DatabaseKey>, KeyError>;
    /// Removes the key with the id `key_id`; nothing kept is not an error.
    async fn remove(&self, key_id: &str) -> Result<(), KeyError>;
}

/// A shared store in memory, for tests.
#[derive(Default)]
pub struct MemorySharedBackupKeys(Mutex<HashMap<String, DatabaseKey>>);

impl MemorySharedBackupKeys {
    /// The ids of the keys kept, sorted.
    pub fn ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = self
            .0
            .lock()
            .map(|keys| keys.keys().cloned().collect())
            .unwrap_or_default();
        ids.sort();
        ids
    }
}

#[async_trait]
impl SharedBackupKeys for MemorySharedBackupKeys {
    async fn put(&self, key: &BackupKey) -> Result<(), KeyError> {
        if !valid_key_id(&key.id) {
            return Err(KeyError::Unavailable);
        }
        self.0
            .lock()
            .map_err(|_| KeyError::Unavailable)?
            .insert(key.id.clone(), key.key.clone());
        Ok(())
    }

    async fn find(&self, key_id: &str) -> Result<Option<DatabaseKey>, KeyError> {
        Ok(self
            .0
            .lock()
            .map_err(|_| KeyError::Unavailable)?
            .get(key_id)
            .cloned())
    }

    async fn remove(&self, key_id: &str) -> Result<(), KeyError> {
        self.0
            .lock()
            .map_err(|_| KeyError::Unavailable)?
            .remove(key_id);
        Ok(())
    }
}

/// Backup keys in memory, for tests: nothing survives the process.
#[derive(Default)]
pub struct MemoryBackupKeys(
    Mutex<HashMap<Uuid, StoredBackupKey>>,
    Option<Arc<dyn SharedBackupKeys>>,
);

impl MemoryBackupKeys {
    /// Keys in memory, with `shared` as the store other devices share.
    pub fn with_shared(shared: Arc<dyn SharedBackupKeys>) -> Self {
        Self(Mutex::default(), Some(shared))
    }
}

#[async_trait]
impl BackupKeyStore for MemoryBackupKeys {
    async fn get(&self, workspace: Uuid) -> Result<Option<StoredBackupKey>, KeyError> {
        Ok(self
            .0
            .lock()
            .map_err(|_| KeyError::Unavailable)?
            .get(&workspace)
            .cloned())
    }

    async fn put(&self, workspace: Uuid, key: &StoredBackupKey) -> Result<(), KeyError> {
        if !valid_key_id(&key.key.id) || !valid_set_id(&key.set_id) {
            return Err(KeyError::Unavailable);
        }
        self.0
            .lock()
            .map_err(|_| KeyError::Unavailable)?
            .insert(workspace, key.clone());
        Ok(())
    }

    async fn find(&self, key_id: &str) -> Result<Option<DatabaseKey>, KeyError> {
        Ok(self
            .0
            .lock()
            .map_err(|_| KeyError::Unavailable)?
            .values()
            .find(|stored| stored.key.id == key_id)
            .map(|stored| stored.key.key.clone()))
    }

    async fn forget(&self, workspace: Uuid) -> Result<(), KeyError> {
        self.0
            .lock()
            .map_err(|_| KeyError::Unavailable)?
            .remove(&workspace);
        Ok(())
    }

    fn shared(&self) -> Option<Arc<dyn SharedBackupKeys>> {
        self.1.clone()
    }
}

/// A backup's file name: the backup set, the key's id and the time it was
/// made, and nothing about the workspace.
pub fn backup_file_name(stored: &StoredBackupKey, at: DateTime<Utc>) -> String {
    format!(
        "backup-{}-{}-{}.{BACKUP_EXTENSION}",
        stored.set_id,
        stored.key.id,
        at.format("%Y%m%dT%H%M%S%3fZ")
    )
}

/// What an automatic backup's name starts with, before
/// [`backup_file_name`]'s: only these are rotated in the folder, so a
/// manual export the member saved there is never deleted.
pub const AUTOMATIC_PREFIX: &str = "auto-";

/// An automatic backup's file name: [`AUTOMATIC_PREFIX`], then a manual
/// backup's name.
pub fn automatic_backup_file_name(stored: &StoredBackupKey, at: DateTime<Utc>) -> String {
    format!("{AUTOMATIC_PREFIX}{}", backup_file_name(stored, at))
}

/// Whether `text` is `length` lowercase hexadecimal digits.
fn lower_hex(text: &str, length: usize) -> bool {
    text.len() == length
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// Whether `id` is a backup key's id: 16 lowercase hexadecimal digits.
pub fn valid_key_id(id: &str) -> bool {
    lower_hex(id, 16)
}

/// Whether `id` is a backup set's id: 8 lowercase hexadecimal digits.
pub fn valid_set_id(id: &str) -> bool {
    lower_hex(id, 8)
}

/// The key id a backup's file name carries, if it is still named as the
/// device named it.
pub fn key_id_in_name(name: &str) -> Option<String> {
    // An automatic backup's name is a manual one's after the prefix.
    let name = name.strip_prefix(AUTOMATIC_PREFIX).unwrap_or(name);
    let stem = name.strip_suffix(&format!(".{BACKUP_EXTENSION}"))?;
    let mut parts = stem.split('-');
    let (Some("backup"), Some(set), Some(key), Some(_time), None) = (
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
    ) else {
        return None;
    };
    (valid_set_id(set) && valid_key_id(key)).then(|| key.to_owned())
}

/// One CSV cell: quoted when it must be, and with `'` before a leading
/// `=`, `+`, `-`, `@`, tab or carriage return, so a spreadsheet does not
/// run it as a formula.
pub fn csv_cell(value: &str) -> String {
    let guarded = if value.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        format!("'{value}")
    } else {
        value.to_owned()
    };
    if guarded.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", guarded.replace('"', "\"\""))
    } else {
        guarded
    }
}

/// One CSV row, ended with CRLF as RFC 4180 has it.
pub fn csv_row<I, S>(cells: I) -> String
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut row = cells
        .into_iter()
        .map(|cell| csv_cell(cell.as_ref()))
        .collect::<Vec<_>>()
        .join(",");
    row.push_str("\r\n");
    row
}

/// A file name for an object's CSV: its API name with anything but
/// letters, digits, `_`, `.` and `-` replaced, so no name reaches outside
/// the archive.
pub fn csv_file_name(api_name: &str) -> String {
    let safe: String = api_name
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '_' | '.' | '-') {
                character
            } else {
                '_'
            }
        })
        .collect();
    let safe = safe.trim_start_matches('.');
    format!("{}.csv", if safe.is_empty() { "object" } else { safe })
}

/// Why an archive could not be written.
#[derive(Debug, thiserror::Error)]
pub enum ArchiveError {
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("the export is too large for one archive")]
    TooLarge,
}

/// A zip archive of stored (uncompressed) entries, written as it goes.
pub struct Archive<W: Write> {
    out: W,
    offset: u64,
    central: Vec<u8>,
    entries: u16,
    time: u16,
    date: u16,
}

impl<W: Write> Archive<W> {
    /// An empty archive whose entries are dated `at`.
    pub fn new(out: W, at: DateTime<Utc>) -> Self {
        let time = ((at.hour() << 11) | (at.minute() << 5) | (at.second() / 2)) as u16;
        let year = at.year().clamp(1980, 2107) - 1980;
        let date = (((year as u32) << 9) | (at.month() << 5) | at.day()) as u16;
        Self {
            out,
            offset: 0,
            central: Vec::new(),
            entries: 0,
            time,
            date,
        }
    }

    /// Adds one file.
    pub fn add(&mut self, name: &str, data: &[u8]) -> Result<(), ArchiveError> {
        let size = u32::try_from(data.len()).map_err(|_| ArchiveError::TooLarge)?;
        let offset = u32::try_from(self.offset).map_err(|_| ArchiveError::TooLarge)?;
        let name_length = u16::try_from(name.len()).map_err(|_| ArchiveError::TooLarge)?;
        self.entries = self.entries.checked_add(1).ok_or(ArchiveError::TooLarge)?;
        let crc = crc32fast::hash(data);
        // Version 2.0, UTF-8 names, stored.
        let mut common = Vec::with_capacity(26);
        common.extend_from_slice(&20_u16.to_le_bytes());
        common.extend_from_slice(&0x0800_u16.to_le_bytes());
        common.extend_from_slice(&0_u16.to_le_bytes());
        common.extend_from_slice(&self.time.to_le_bytes());
        common.extend_from_slice(&self.date.to_le_bytes());
        common.extend_from_slice(&crc.to_le_bytes());
        common.extend_from_slice(&size.to_le_bytes());
        common.extend_from_slice(&size.to_le_bytes());
        common.extend_from_slice(&name_length.to_le_bytes());
        common.extend_from_slice(&0_u16.to_le_bytes());

        let mut local = Vec::with_capacity(30 + name.len());
        local.extend_from_slice(&0x0403_4b50_u32.to_le_bytes());
        local.extend_from_slice(&common);
        local.extend_from_slice(name.as_bytes());
        self.out.write_all(&local)?;
        self.out.write_all(data)?;
        self.offset += (local.len() + data.len()) as u64;

        self.central
            .extend_from_slice(&0x0201_4b50_u32.to_le_bytes());
        self.central.extend_from_slice(&20_u16.to_le_bytes());
        self.central.extend_from_slice(&common);
        // Comment length, disk, internal and external attributes.
        self.central.extend_from_slice(&[0; 10]);
        self.central.extend_from_slice(&offset.to_le_bytes());
        self.central.extend_from_slice(name.as_bytes());
        Ok(())
    }

    /// Writes the central directory and returns the writer.
    pub fn finish(mut self) -> Result<W, ArchiveError> {
        let start = u32::try_from(self.offset).map_err(|_| ArchiveError::TooLarge)?;
        let size = u32::try_from(self.central.len()).map_err(|_| ArchiveError::TooLarge)?;
        start.checked_add(size).ok_or(ArchiveError::TooLarge)?;
        self.out.write_all(&self.central)?;
        let mut end = Vec::with_capacity(22);
        end.extend_from_slice(&0x0605_4b50_u32.to_le_bytes());
        end.extend_from_slice(&[0; 4]);
        end.extend_from_slice(&self.entries.to_le_bytes());
        end.extend_from_slice(&self.entries.to_le_bytes());
        end.extend_from_slice(&size.to_le_bytes());
        end.extend_from_slice(&start.to_le_bytes());
        end.extend_from_slice(&0_u16.to_le_bytes());
        self.out.write_all(&end)?;
        self.out.flush()?;
        Ok(self.out)
    }
}

/// Writes the readable export of a local workspace to `path`, reading as
/// the workspace's owner through the engine: every object the owner can
/// read, with the fields they can read, and every record that is not
/// deleted, archived ones included.
pub(crate) async fn write_readable(
    engine: &platform_objects::ObjectService,
    workspace: &crate::app::LocalWorkspace,
    path: &std::path::Path,
    at: DateTime<Utc>,
) -> Result<(), crate::app::LocalError> {
    let file = std::fs::File::create_new(path)
        .map_err(|error| crate::app::LocalError::Storage(error.to_string()))?;
    // From here on the file is this export's own, so a failure removes it;
    // one that was already there is never touched.
    let written = fill_readable(engine, workspace, file, at).await;
    if written.is_err() {
        let _ = std::fs::remove_file(path);
    }
    written
}

async fn fill_readable(
    engine: &platform_objects::ObjectService,
    workspace: &crate::app::LocalWorkspace,
    file: std::fs::File,
    at: DateTime<Utc>,
) -> Result<(), crate::app::LocalError> {
    use crate::app::LocalError;
    use platform_objects::service::ListRecords;
    use platform_objects::RecordStatus;
    let failed = |error: &dyn std::fmt::Display| LocalError::Storage(error.to_string());
    let mut archive = Archive::new(std::io::BufWriter::new(file), at);
    let mut definitions = Vec::new();
    let mut names = std::collections::BTreeSet::new();
    let objects = engine
        .list_objects()
        .await
        .map_err(|error| failed(&error))?;
    for (listed, _) in objects {
        if !listed.is_active() {
            continue;
        }
        let (object, flags, access) = engine
            .describe_with_field_access(&listed.api_name)
            .await
            .map_err(|error| failed(&error))?;
        if !flags.read {
            continue;
        }
        let fields: Vec<&platform_objects::FieldDefinition> = object
            .fields
            .iter()
            .filter(|field| access.get(&field.api_name).is_some_and(|field| field.read))
            .collect();
        definitions.push(serde_json::json!({
            "api_name": object.api_name,
            "label": object.label,
            "plural_label": object.plural_label,
            "description": object.description,
            "fields": fields.iter().map(|field| serde_json::json!({
                "api_name": field.api_name,
                "label": field.label,
                "type": field.field_type,
                "required": field.required,
                "options": field.options,
                "reference_object": field.reference_object,
                "reference_objects": field.reference_objects,
                "formula": field.formula,
            })).collect::<Vec<_>>(),
        }));

        let mut csv = csv_row(
            ["Id", "Name", "Owner", "Created", "Updated"]
                .into_iter()
                .map(str::to_owned)
                .chain(fields.iter().map(|field| field.label.clone())),
        );
        let mut cursor = None;
        loop {
            let page = engine
                .list_records(
                    &object.api_name,
                    ListRecords {
                        status: RecordStatus::All,
                        limit: Some(platform_objects::service::LIST_LIMIT_MAX),
                        cursor: cursor.take(),
                        ..ListRecords::default()
                    },
                )
                .await
                .map_err(|error| failed(&error))?;
            for record in page.records {
                let owner = match record.owner_id {
                    Some(owner) if owner == workspace.owner_id => workspace.owner_name.clone(),
                    Some(owner) => owner.to_string(),
                    None => String::new(),
                };
                csv.push_str(&csv_row(
                    [
                        record.public_id.clone(),
                        record.name.clone(),
                        owner,
                        record.created_at.to_rfc3339(),
                        record.updated_at.to_rfc3339(),
                    ]
                    .into_iter()
                    .chain(fields.iter().map(|field| {
                        match field.field_type.holds_files() {
                            // The export does not carry the files yet,
                            // so it names none (ADR 0055 §9).
                            true => String::new(),
                            false => cell_text(record.values.get(&field.api_name)),
                        }
                    })),
                ));
            }
            match page.next_cursor {
                Some(next) => cursor = Some(next),
                None => break,
            }
        }
        // Two objects whose names differ only in characters a file name
        // cannot hold still get a file each.
        let mut name = csv_file_name(&object.api_name);
        let mut count = 2;
        while !names.insert(name.clone()) {
            name = format!(
                "{}-{count}.csv",
                csv_file_name(&object.api_name).trim_end_matches(".csv")
            );
            count += 1;
        }
        archive
            .add(&name, csv.as_bytes())
            .map_err(|error| failed(&error))?;
    }
    let objects = serde_json::to_vec_pretty(&definitions).map_err(|error| failed(&error))?;
    archive
        .add("objects.json", &objects)
        .map_err(|error| failed(&error))?;
    archive.finish().map_err(|error| failed(&error))?;
    Ok(())
}

/// A value as a spreadsheet cell: text as it is, numbers and booleans as
/// written, lists and objects as JSON, and nothing for no value.
fn cell_text(value: Option<&serde_json::Value>) -> String {
    match value {
        None | Some(serde_json::Value::Null) => String::new(),
        Some(serde_json::Value::String(text)) => text.clone(),
        Some(other) => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_recovery_key_reads_back_as_written_and_as_typed() {
        let key = RecoveryKey::generate().expect("key");
        let shown = key.display();
        assert_eq!(shown.len(), 39);
        assert_eq!(shown.split('-').count(), 8);
        let read = RecoveryKey::parse(&shown).expect("parse");
        assert_eq!(read.0, key.0);
        let typed = shown.to_lowercase().replace('-', " ").replace('0', "o");
        assert_eq!(RecoveryKey::parse(&typed).expect("typed").0, key.0);
        assert!(RecoveryKey::parse(&shown[..38]).is_none());
        assert!(RecoveryKey::parse(&format!("{shown}0")).is_none());
        assert!(RecoveryKey::parse(&shown.replacen(|c: char| c != '-', "U", 1)).is_none());
    }

    #[test]
    fn the_backup_key_follows_from_the_recovery_key_alone() {
        let one = RecoveryKey::parse("0000-0000-0000-0000-0000-0000-0000-0001").expect("key");
        let again = RecoveryKey::parse("00000000000000000000000000000001").expect("key");
        let other = RecoveryKey::parse("0000-0000-0000-0000-0000-0000-0000-0002").expect("key");
        let (one, again, other) = (
            one.backup_key().expect("derive"),
            again.backup_key().expect("derive"),
            other.backup_key().expect("derive"),
        );
        assert_eq!(one.id, again.id);
        assert_eq!(one.key, again.key);
        assert_ne!(one.id, other.id);
        assert_ne!(one.key, other.key);
        assert_eq!(one.id.len(), 16);
    }

    #[test]
    fn a_backup_name_carries_only_its_set_key_and_time() {
        let stored = StoredBackupKey::new(BackupKey {
            id: "0123456789abcdef".into(),
            key: DatabaseKey::generate(),
        })
        .expect("set");
        let at = DateTime::parse_from_rfc3339("2026-12-06T08:53:00Z")
            .expect("time")
            .with_timezone(&Utc);
        let name = backup_file_name(&stored, at);
        assert_eq!(
            name,
            format!(
                "backup-{}-0123456789abcdef-20261206T085300000Z.workspace-backup",
                stored.set_id
            )
        );
        assert_eq!(key_id_in_name(&name).as_deref(), Some("0123456789abcdef"));
        // An automatic backup's name holds its key id too, so it restores
        // with a key the device holds.
        let automatic = automatic_backup_file_name(&stored, at);
        assert_eq!(automatic, format!("auto-{name}"));
        assert_eq!(
            key_id_in_name(&automatic).as_deref(),
            Some("0123456789abcdef")
        );
        assert_eq!(key_id_in_name(&format!("auto-auto-{name}")), None);
        assert_eq!(key_id_in_name(&format!("other-{name}")), None);
        assert_eq!(key_id_in_name("backup (1).workspace-backup"), None);
        assert_eq!(key_id_in_name("notes.txt"), None);
    }

    #[test]
    fn cells_are_quoted_and_formulas_disarmed() {
        assert_eq!(csv_cell("plain"), "plain");
        assert_eq!(csv_cell("a,b"), "\"a,b\"");
        assert_eq!(csv_cell("say \"hi\""), "\"say \"\"hi\"\"\"");
        assert_eq!(csv_cell("=HYPERLINK(\"x\")"), "\"'=HYPERLINK(\"\"x\"\")\"");
        assert_eq!(csv_cell("+1"), "'+1");
        assert_eq!(csv_cell("-2"), "'-2");
        assert_eq!(csv_cell("@sum"), "'@sum");
        assert_eq!(csv_cell("\tx"), "'\tx");
        assert_eq!(csv_cell("\rx"), "\"'\rx\"");
        assert_eq!(csv_row(["a", "b,c"]), "a,\"b,c\"\r\n");
        assert_eq!(
            csv_file_name("platform.contacts:person"),
            "platform.contacts_person.csv"
        );
        assert_eq!(csv_file_name("../../etc"), "_.._etc.csv");
        assert_eq!(csv_file_name(""), "object.csv");
    }

    #[test]
    fn the_archive_is_a_zip_others_can_read() {
        let at = DateTime::parse_from_rfc3339("2026-12-06T08:53:00Z")
            .expect("time")
            .with_timezone(&Utc);
        let mut archive = Archive::new(Vec::new(), at);
        archive.add("objects.json", b"[]").expect("add");
        archive.add("people.csv", b"Id,Name\r\n").expect("add");
        let bytes = archive.finish().expect("finish");
        // The end of central directory says two entries, and the first
        // local header holds the first name and its data.
        let end = &bytes[bytes.len() - 22..];
        assert_eq!(&end[..4], &0x0605_4b50_u32.to_le_bytes());
        assert_eq!(u16::from_le_bytes([end[10], end[11]]), 2);
        assert_eq!(&bytes[..4], &0x0403_4b50_u32.to_le_bytes());
        assert_eq!(&bytes[30..42], b"objects.json");
        assert_eq!(&bytes[42..44], b"[]");
        let crc = u32::from_le_bytes([bytes[14], bytes[15], bytes[16], bytes[17]]);
        assert_eq!(crc, crc32fast::hash(b"[]"));
    }
}
