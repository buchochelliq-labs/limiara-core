//! Files in a record's fields (ADR 0055 §§2, 4, 5, 7 and 8): adding one,
//! reading one, seeing and putting back those removed, and what changed
//! after a signature.
//!
//! The engine decides who may do each, by the code an ordinary read or save
//! goes through, and only it writes a reference into a record
//! ([`crate::file_values`]). The bytes are [`RecordFiles`]'s.
//!
//! **Adding** is one change of a saved record, made by a [`FileSave`]. It
//! holds the image, and with it the sweep's note, until the save is over,
//! so whoever starts one keeps it until [`FileSave::save`] answers that the
//! file is saved or refused.
//!
//! A field the caller may not read is answered as one the object does not
//! have, before anything else about it is looked at.

use crate::automation::Run;
use crate::events::record_target;
use crate::field_security::FIELD_NOT_WRITABLE;
use crate::file_values::{self, FILE_TEXT_INVALID};
use crate::record_files::{
    AttachFile, PendingFile, RecordFile, RecordFiles, RefusedImage, Unsaved,
};
use crate::recycle_bin::RECYCLE_BIN_RETENTION;
use crate::service::{MutationContext, ObjectService};
use crate::{
    FieldDefinition, FieldType, ObjectAccess, ObjectDefinition, ObjectError, ObjectTx, Record,
    ValidationIssue,
};
use async_trait::async_trait;
use chrono::{DateTime, SecondsFormat, SubsecRound, Utc};
use platform_audit::AuditEvent;
use platform_storage::files::{new_file_id, FileError};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use uuid::Uuid;

/// The most bytes a stored photo, its preview and a signature have.
pub const PHOTO_BYTES_MAX: usize = 2 * 1024 * 1024;
pub const PREVIEW_BYTES_MAX: usize = 64 * 1024;
pub const SIGNATURE_BYTES_MAX: usize = 200 * 1024;
/// A photo's long edge at most.
pub const PHOTO_EDGE_MAX: u32 = 2048;
/// A signature's width and height at most.
pub const SIGNATURE_SIZE_MAX: (u32, u32) = (1200, 600);

/// The field holds as many photos as it may.
pub const TOO_MANY_FILES: &str = "records.too_many_files";
/// The field holds another signature than the one to be replaced.
pub const SIGNATURE_CHANGED: &str = "records.signature_changed";
/// The record never had the version said to have been shown.
pub const SHOWN_VERSION_INVALID: &str = "records.shown_version_invalid";
/// A replaced or removed signature is only shown.
pub const SIGNATURE_NOT_RESTORED: &str = "files.signature_not_restored";
/// The audit entry of a removed file its member deleted before its day.
const FILE_ERASED: &str = "records.record.file_erased";

/// What a photo and a signature are answered as.
pub const PHOTO_TYPE: &str = "image/jpeg";
pub const SIGNATURE_TYPE: &str = "image/png";

/// An image that is not what a field stores.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the image cannot be stored")]
pub struct ImageRefused;

/// An image made safe to store and show (ADR 0055 §6), by whatever decoded
/// and encoded it again. Making one checks its kind and its limits once
/// more, but not its content: never make one of bytes that were only
/// received.
pub struct CleanImage {
    kind: FieldType,
    original: Vec<u8>,
    preview: Option<Vec<u8>>,
    width: u32,
    height: u32,
}

impl std::fmt::Debug for CleanImage {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("CleanImage")
            .field("kind", &self.kind)
            .field("bytes", &self.original.len())
            .finish_non_exhaustive()
    }
}

impl CleanImage {
    /// A photo and its preview, both JPEG.
    pub fn photo(
        jpeg: Vec<u8>,
        preview: Vec<u8>,
        (width, height): (u32, u32),
    ) -> Result<Self, ImageRefused> {
        let sides = 1..=PHOTO_EDGE_MAX;
        let is_jpeg = |bytes: &[u8]| bytes.starts_with(&[0xFF, 0xD8, 0xFF]);
        let fits = jpeg.len() <= PHOTO_BYTES_MAX
            && preview.len() <= PREVIEW_BYTES_MAX
            && sides.contains(&width)
            && sides.contains(&height);
        if !fits || !is_jpeg(&jpeg) || !is_jpeg(&preview) {
            return Err(ImageRefused);
        }
        Ok(Self {
            kind: FieldType::Photos,
            original: jpeg,
            preview: Some(preview),
            width,
            height,
        })
    }

    /// A signature, PNG.
    pub fn signature(png: Vec<u8>, (width, height): (u32, u32)) -> Result<Self, ImageRefused> {
        let fits = png.len() <= SIGNATURE_BYTES_MAX
            && (1..=SIGNATURE_SIZE_MAX.0).contains(&width)
            && (1..=SIGNATURE_SIZE_MAX.1).contains(&height);
        if !fits || !png.starts_with(b"\x89PNG\r\n\x1a\n") {
            return Err(ImageRefused);
        }
        Ok(Self {
            kind: FieldType::Signature,
            original: png,
            preview: None,
            width,
            height,
        })
    }

    /// The image as it will be stored.
    pub fn original(&self) -> &[u8] {
        &self.original
    }
}

/// Where a photo came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhotoSource {
    Camera,
    Library,
}

/// What is kept beside an image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileDetails {
    Photo {
        source: PhotoSource,
        caption: Option<String>,
    },
    Signature {
        /// The name of the person signing, as typed.
        signer: String,
        /// The signature the member was asked about replacing.
        replaces: Option<Uuid>,
    },
}

/// A field of a record the caller may add a file to, as it was when they
/// began: to be asked before an image is taken or received. The save checks
/// all of it again.
#[derive(Debug, Clone)]
pub struct FileTarget {
    object: String,
    record: String,
    field: String,
    record_id: Uuid,
    field_id: Uuid,
    kind: FieldType,
    version: i64,
    room: usize,
}

impl FileTarget {
    /// The object, the record and the field, as the caller named them.
    pub fn place(&self) -> (&str, &str, &str) {
        (&self.object, &self.record, &self.field)
    }

    /// That a file for this place could not be saved. Its time is the finest
    /// the database keeps, so it is the same once it is there.
    pub fn refused(&self, id: Uuid, at: DateTime<Utc>, code: &str) -> RefusedImage {
        RefusedImage {
            id,
            record_id: self.record_id,
            field_id: self.field_id,
            at: at.trunc_subsecs(6),
            code: code.to_owned(),
        }
    }

    /// How many more files the field could take when this was asked for; a
    /// signature can always be replaced.
    pub fn room(&self) -> usize {
        self.room
    }

    /// The refusal of one more file when there is no room.
    pub fn full(&self) -> Option<ObjectError> {
        (self.room == 0).then(|| too_many(&self.field))
    }

    /// `Photos` or `Signature`.
    pub fn kind(&self) -> FieldType {
        self.kind
    }

    /// Says which version of the record the person signing was shown, which
    /// is then what their signature is of. Left out, it is the version the
    /// record had when this target was asked for.
    pub fn shown_at(mut self, version: i64) -> Result<Self, ObjectError> {
        if !(1..=self.version).contains(&version) {
            return Err(ObjectError::invalid(
                "shown_version",
                SHOWN_VERSION_INVALID,
                "the record never had this version",
            ));
        }
        self.version = version;
        Ok(self)
    }
}

/// A removed file that can still be seen.
#[derive(Debug, Clone, PartialEq)]
pub struct RemovedFile {
    /// The reference the record held.
    pub reference: Value,
    pub removed_at: DateTime<Utc>,
    /// When it is erased; `None` while the workspace has no removal date,
    /// and so erases nothing yet.
    pub erased_from: Option<DateTime<Utc>>,
}

/// An image that could not be saved, as a member who may read its record and
/// its field is told of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefusedFile {
    pub id: Uuid,
    /// The object's API name, the record's public id and the field's API
    /// name.
    pub object: String,
    pub record: String,
    pub field: String,
    /// `Photos` or `Signature`.
    pub kind: FieldType,
    pub at: DateTime<Utc>,
    pub code: String,
}

/// What changed on a record after its signature.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangedAfterSigning {
    /// The signature asked about; `None` when the field holds none.
    pub signature: Option<Uuid>,
    /// Whether the object keeps the history this is read from.
    pub tracked: bool,
    /// The fields, `name` and `owner` among them, by API name.
    pub fields: Vec<String>,
    /// Whether anything else the caller may read changed too, which history
    /// did not record: the list is then not all of it.
    pub unrecorded: bool,
}

/// What a caller must be able to do with the field.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Need {
    Read,
    Change,
}

struct Found {
    access: ObjectAccess,
    object: ObjectDefinition,
    record: Record,
    field: FieldDefinition,
}

impl ObjectService {
    /// The field, on a record in use that the caller sees, or the refusal.
    async fn file_field(
        &self,
        tx: &mut dyn ObjectTx,
        (object, record, field): (&str, &str, &str),
        need: Need,
    ) -> Result<Found, ObjectError> {
        let access = self.access(tx).await?;
        let object = self.active_object(tx, object).await?;
        let flags = access.for_object(object.id);
        if !flags.read {
            return Err(ObjectError::NotFound);
        }
        let record = tx
            .record(object.id, record)
            .await?
            .filter(|record| record.deleted_at.is_none())
            .ok_or(ObjectError::NotFound)?;
        let rights = self.rights_on(tx, &access, &object, &record).await?;
        if !rights.read {
            return Err(ObjectError::NotFound);
        }
        let field = object
            .field(field)
            .filter(|field| field.field_type.holds_files() && access.field(field).read)
            .cloned()
            .ok_or(ObjectError::NotFound)?;
        if need == Need::Change {
            if !flags.edit || !rights.edit {
                return Err(ObjectError::PermissionDenied);
            }
            if !access.field(&field).edit {
                return Err(ObjectError::Refused(
                    FIELD_NOT_WRITABLE,
                    vec![ValidationIssue::new(
                        field.api_name.clone(),
                        FIELD_NOT_WRITABLE,
                        "you may read this field but not change it",
                    )],
                ));
            }
        }
        Ok(Found {
            access,
            object,
            record,
            field,
        })
    }

    /// An assistant is not offered these fields (ADR 0055 §1).
    fn refuse_an_assistant(&self) -> Result<(), ObjectError> {
        match self.marks_an_assistant() {
            true => Err(ObjectError::PermissionDenied),
            false => Ok(()),
        }
    }

    /// Whether the caller may add a file to the field, and where it goes.
    pub async fn file_target(
        &self,
        object: &str,
        record: &str,
        field: &str,
    ) -> Result<FileTarget, ObjectError> {
        self.refuse_an_assistant()?;
        let mut tx = self.begin().await?;
        let found = self
            .file_field(tx.as_mut(), (object, record, field), Need::Change)
            .await?;
        tx.commit().await?;
        let room = match found.field.field_type {
            FieldType::Photos => {
                let held = found.record.values.get(&found.field.api_name);
                file_values::photos_max(&found.field)
                    .saturating_sub(file_values::references(held).len())
            }
            _ => 1,
        };
        Ok(FileTarget {
            object: object.to_owned(),
            record: record.to_owned(),
            field: field.to_owned(),
            record_id: found.record.id,
            field_id: found.field.id,
            kind: found.field.field_type,
            version: found.record.version,
            room,
        })
    }

    /// What will be added to the field once its image is ready, checked as
    /// far as it can be without the image. The file has its id from here,
    /// and the time it was added or signed is the engine's own, now.
    pub fn accept_file(
        &self,
        target: FileTarget,
        details: FileDetails,
        context: MutationContext,
    ) -> Result<AcceptedFile, Unprepared> {
        let text = |text: &str| {
            file_values::short_text(text)
                .map_err(|detail| ObjectError::invalid(&target.field, FILE_TEXT_INVALID, detail))
        };
        let at = self.stamp_time().trunc_subsecs(6);
        let mut held = Map::new();
        let replaces = match (target.kind, details) {
            (FieldType::Photos, FileDetails::Photo { source, caption }) => {
                held.insert(
                    "source".into(),
                    json!(match source {
                        PhotoSource::Camera => "camera",
                        PhotoSource::Library => "library",
                    }),
                );
                held.insert("added_at".into(), time(at));
                if let Some(caption) = caption.as_deref().map(text).transpose()?.flatten() {
                    held.insert("caption".into(), Value::String(caption));
                }
                None
            }
            (FieldType::Signature, FileDetails::Signature { signer, replaces }) => {
                let signer = text(&signer)?.ok_or_else(|| {
                    ObjectError::invalid(
                        &target.field,
                        FILE_TEXT_INVALID,
                        "enter the name of the person signing",
                    )
                })?;
                held.insert("signer".into(), Value::String(signer));
                held.insert("signed_at".into(), time(at));
                // What was on the record when it was signed. The version it
                // is saved as is added with the save.
                held.insert("signed_version".into(), json!(target.version));
                replaces
            }
            _ => return Err(ImageRefused.into()),
        };
        Ok(AcceptedFile {
            id: new_file_id()?,
            at,
            engine: self.clone(),
            target,
            held,
            replaces,
            context,
        })
    }

    /// An image on its way to the field, with nothing written yet:
    /// [`Self::accept_file`] and [`AcceptedFile::with_image`] in one.
    pub fn new_file(
        &self,
        files: &RecordFiles,
        target: FileTarget,
        image: CleanImage,
        details: FileDetails,
        context: MutationContext,
    ) -> Result<FileSave, Unprepared> {
        self.accept_file(target, details, context)?
            .with_image(files, image)
    }

    /// The images that could not be saved, those in `more` too, which the
    /// workspace does not keep yet: only of records and fields the caller may
    /// read. A record in the recycle bin is one of them, since that is often
    /// why.
    pub async fn refused_files(
        &self,
        more: &[RefusedImage],
    ) -> Result<Vec<RefusedFile>, ObjectError> {
        let mut tx = self.begin().await?;
        let mut all = tx.refused_files().await?;
        all.extend(
            more.iter()
                .filter(|one| !all.iter().any(|other| other.id == one.id))
                .cloned()
                .collect::<Vec<_>>(),
        );
        let mut told = Vec::new();
        if !all.is_empty() {
            let access = self.access(tx.as_mut()).await?;
            for one in all {
                told.extend(self.refused_file_in(tx.as_mut(), &access, one).await?);
            }
        }
        tx.commit().await?;
        Ok(told)
    }

    async fn refused_file_in(
        &self,
        tx: &mut dyn ObjectTx,
        access: &ObjectAccess,
        refused: RefusedImage,
    ) -> Result<Option<RefusedFile>, ObjectError> {
        let Some(record) = tx.record_by_id(refused.record_id).await? else {
            return Ok(None);
        };
        let Some(object) = tx
            .object_by_id(record.object_id)
            .await?
            .filter(ObjectDefinition::is_active)
        else {
            return Ok(None);
        };
        let field = object
            .fields
            .iter()
            .find(|field| field.id == refused.field_id && field.field_type.holds_files())
            .filter(|field| access.field(field).read);
        let Some(field) = field else {
            return Ok(None);
        };
        if !self.rights_on(tx, access, &object, &record).await?.read {
            return Ok(None);
        }
        Ok(Some(RefusedFile {
            id: refused.id,
            object: object.api_name.clone(),
            record: record.public_id,
            field: field.api_name.clone(),
            kind: field.field_type,
            at: refused.at,
            code: refused.code,
        }))
    }

    /// The member saw that this image could not be saved. One they may not
    /// be told of stays; whether it was theirs to hide is the answer.
    pub async fn refused_file_seen(
        &self,
        id: Uuid,
        more: &[RefusedImage],
    ) -> Result<bool, ObjectError> {
        if !self
            .refused_files(more)
            .await?
            .iter()
            .any(|one| one.id == id)
        {
            return Ok(false);
        }
        let mut tx = self.begin().await?;
        tx.forget_refused_file(id).await?;
        tx.commit().await?;
        Ok(true)
    }

    /// Checks that the caller may read a file the record holds, and answers
    /// its type. Anything else is not found.
    pub async fn held_file(
        &self,
        object: &str,
        record: &str,
        field: &str,
        file: Uuid,
    ) -> Result<&'static str, ObjectError> {
        let mut tx = self.begin().await?;
        let found = self
            .file_field(tx.as_mut(), (object, record, field), Need::Read)
            .await?;
        let held = file_values::reference(found.record.values.get(&found.field.api_name), file);
        // The reference says it, and the file's own row: neither alone.
        let row = tx.record_file(file).await?.filter(|row| {
            row.record_id == found.record.id
                && row.field_id == found.field.id
                && row.removed_at.is_none()
        });
        tx.commit().await?;
        match (held, row) {
            (Some(_), Some(_)) => Ok(media_type(found.field.field_type)),
            _ => Err(ObjectError::NotFound),
        }
    }

    /// The files the field no longer holds that wait to be erased, the last
    /// removed first. They are there to undo a change, so only for those who
    /// may change the field.
    pub async fn removed_files(
        &self,
        object: &str,
        record: &str,
        field: &str,
    ) -> Result<Vec<RemovedFile>, ObjectError> {
        let mut tx = self.begin().await?;
        let found = self
            .file_field(tx.as_mut(), (object, record, field), Need::Change)
            .await?;
        let removed = tx.removed_files(found.record.id, found.field.id).await?;
        let from = tx
            .removal_state()
            .await?
            .and_then(|state| state.removes_from);
        tx.commit().await?;
        Ok(removed
            .into_iter()
            .map(|(reference, removed_at)| RemovedFile {
                reference,
                removed_at,
                erased_from: from.map(|from| from.max(removed_at + RECYCLE_BIN_RETENTION)),
            })
            .collect())
    }

    /// The reference of one removed file of the field.
    async fn removed_file_in(
        &self,
        tx: &mut dyn ObjectTx,
        found: &Found,
        file: Uuid,
    ) -> Result<Value, ObjectError> {
        tx.removed_files(found.record.id, found.field.id)
            .await?
            .into_iter()
            .map(|(reference, _)| reference)
            .find(|reference| file_values::reference(Some(reference), file).is_some())
            .ok_or(ObjectError::NotFound)
    }

    /// Checks that the caller may read a removed file of the field, and
    /// answers its type, as [`Self::held_file`].
    pub async fn removed_file(
        &self,
        object: &str,
        record: &str,
        field: &str,
        file: Uuid,
    ) -> Result<&'static str, ObjectError> {
        let mut tx = self.begin().await?;
        let found = self
            .file_field(tx.as_mut(), (object, record, field), Need::Change)
            .await?;
        self.removed_file_in(tx.as_mut(), &found, file).await?;
        tx.commit().await?;
        Ok(media_type(found.field.field_type))
    }

    /// Puts a removed photo back, last in the list, as a change of the
    /// record. It counts towards the field's limit.
    pub async fn restore_file(
        &self,
        object: &str,
        record: &str,
        field: &str,
        file: Uuid,
        context: MutationContext,
    ) -> Result<Record, ObjectError> {
        self.refuse_an_assistant()?;
        let mut run = Run::default();
        let result = self
            .restore_file_in((object, record, field), file, context, &mut run)
            .await;
        self.keep_failed_runs(run, result).await
    }

    async fn restore_file_in(
        &self,
        at: (&str, &str, &str),
        file: Uuid,
        context: MutationContext,
        run: &mut Run,
    ) -> Result<Record, ObjectError> {
        let mut tx = self.begin().await?;
        let found = self.file_field(tx.as_mut(), at, Need::Change).await?;
        let reference = self.removed_file_in(tx.as_mut(), &found, file).await?;
        refuse_signature(&found.field)?;
        let photos = with_photo(&found.field, &found.record, reference)?;
        let record = self
            .write_files(tx.as_mut(), &found, photos, context, run)
            .await?;
        tx.commit().await?;
        self.with_formula(&found.object, Self::project(&found.object, record))
            .await
    }

    /// Erases a removed photo before its day. Its file goes with the commit
    /// and it cannot be put back.
    pub async fn erase_removed_file(
        &self,
        object: &str,
        record: &str,
        field: &str,
        file: Uuid,
        context: MutationContext,
    ) -> Result<(), ObjectError> {
        self.refuse_an_assistant()?;
        let mut tx = self.begin().await?;
        let found = self
            .file_field(tx.as_mut(), (object, record, field), Need::Change)
            .await?;
        self.removed_file_in(tx.as_mut(), &found, file).await?;
        refuse_signature(&found.field)?;
        if tx.erase_files(&[file]).await? != 1 {
            return Err(ObjectError::NotFound);
        }
        let evidence = self.evidence(context);
        tx.append_audit(&AuditEvent::with_context(
            Some(evidence.tenant_id),
            evidence.actor_id,
            evidence.correlation_id,
            evidence.causation_id,
            FILE_ERASED,
            record_target(&found.record),
            json!({
                "object": found.object.api_name,
                "field": found.field.api_name,
                "file": file,
                "source": evidence.source,
            }),
        ))
        .await?;
        tx.commit().await
    }

    /// The tracked fields changed since the record's signature was made
    /// (ADR 0055 §8), by the versions of the record and never by times,
    /// which are the phone's and can be turned back. Fields the caller may
    /// not read are left out. Changes history did not record, because the
    /// object or the field kept none at the time, are said to be there.
    pub async fn changed_after_signing(
        &self,
        object: &str,
        record: &str,
        field: &str,
    ) -> Result<ChangedAfterSigning, ObjectError> {
        let mut tx = self.begin().await?;
        let found = self
            .file_field(tx.as_mut(), (object, record, field), Need::Read)
            .await?;
        if found.field.field_type != FieldType::Signature {
            return Err(ObjectError::NotFound);
        }
        let held = file_values::references(found.record.values.get(&found.field.api_name));
        // Not the version it was saved as: what an automation changed in that
        // very save, or an edit made while the image waited, came after it.
        let signed = held
            .first()
            .and_then(|held| held.get("signed_version"))
            .and_then(Value::as_i64);
        let (mut changed, mut unrecorded) = (Vec::new(), false);
        if let Some(signed) = signed {
            let hidden = self
                .hidden_fields(tx.as_mut(), &found.access, &found.object)
                .await?;
            let told = |name: &String| match name.as_str() {
                "name" | "owner" => true,
                crate::values::NOTES => found.object.notes_enabled,
                name => {
                    name != found.field.api_name
                        && found.object.field(name).is_some()
                        && !hidden.contains(name)
                }
            };
            changed = tx.fields_changed_after(found.record.id, signed).await?;
            changed.retain(told);
            // A write that does not say what it changed may have changed
            // anything. One that changed only what this caller may not read
            // is not told of, as with the history of such a field.
            unrecorded = tx
                .unrecorded_after(found.record.id, signed)
                .await?
                .is_none_or(|fields| fields.iter().any(told));
        }
        tx.commit().await?;
        Ok(ChangedAfterSigning {
            signature: held.first().and_then(|held| file_values::file_id(held)),
            tracked: found.object.track_history,
            fields: changed,
            unrecorded,
        })
    }

    /// Writes the field's references through the ordinary save.
    async fn write_files(
        &self,
        tx: &mut dyn ObjectTx,
        found: &Found,
        value: Value,
        context: MutationContext,
        run: &mut Run,
    ) -> Result<Record, ObjectError> {
        self.update_existing_with(
            tx,
            Some(&found.access),
            &found.object,
            found.record.clone(),
            &Map::new(),
            Some((found.field.api_name.clone(), value)),
            context,
            run,
        )
        .await
    }

    /// Follows the files a save took from the record's fields or gave back:
    /// those it no longer holds wait from now to be erased, keeping the
    /// reference that shows them. Answers the ids for the audit entry.
    pub(crate) async fn settle_files(
        &self,
        tx: &mut dyn ObjectTx,
        object: &ObjectDefinition,
        before: &BTreeMap<String, Value>,
        after: &BTreeMap<String, Value>,
        at: DateTime<Utc>,
    ) -> Result<Option<Value>, ObjectError> {
        let (mut added, mut removed) = (Vec::new(), Vec::new());
        for field in &object.fields {
            if !field.is_active() || !field.field_type.holds_files() {
                continue;
            }
            let (before, after) = (before.get(&field.api_name), after.get(&field.api_name));
            for reference in file_values::references(before) {
                let Some(id) = file_values::file_id(reference) else {
                    continue;
                };
                if file_values::reference(after, id).is_none() {
                    // An erased file has nothing left to wait for.
                    if tx.set_file_removed(id, Some(at)).await? {
                        tx.keep_file_reference(id, &Value::Object(reference.clone()))
                            .await?;
                    }
                    removed.push(id);
                }
            }
            for id in file_values::references(after)
                .into_iter()
                .filter_map(file_values::file_id)
            {
                if file_values::reference(before, id).is_none() {
                    // A new file waits for nothing, and one put back no more.
                    if !tx.set_file_removed(id, None).await? {
                        return Err(ObjectError::NotFound);
                    }
                    added.push(id);
                }
            }
        }
        if !removed.is_empty() {
            self.note_removal_clock(tx, at).await?;
        }
        Ok((!added.is_empty() || !removed.is_empty())
            .then(|| json!({"added": added, "removed": removed})))
    }
}

fn media_type(kind: FieldType) -> &'static str {
    match kind {
        FieldType::Signature => SIGNATURE_TYPE,
        _ => PHOTO_TYPE,
    }
}

fn time(at: DateTime<Utc>) -> Value {
    Value::String(at.to_rfc3339_opts(SecondsFormat::Secs, true))
}

/// A signature that was replaced or removed is shown and kept its 15 days:
/// it is neither put back nor hurried away (ADR 0055 §5).
fn refuse_signature(field: &FieldDefinition) -> Result<(), ObjectError> {
    match field.field_type {
        FieldType::Signature => Err(ObjectError::Conflict(SIGNATURE_NOT_RESTORED)),
        _ => Ok(()),
    }
}

fn too_many(field: &str) -> ObjectError {
    ObjectError::invalid(field, TOO_MANY_FILES, "Remove a photo to add another.")
}

/// The field's photos as they are now, and one more.
fn with_photo(
    field: &FieldDefinition,
    record: &Record,
    photo: Value,
) -> Result<Value, ObjectError> {
    let mut photos = match record.values.get(&field.api_name) {
        Some(Value::Array(photos)) => photos.clone(),
        _ => Vec::new(),
    };
    if photos.len() >= file_values::photos_max(field) {
        return Err(too_many(&field.api_name));
    }
    photos.push(photo);
    Ok(Value::Array(photos))
}

/// Why no file could be prepared.
#[derive(Debug, thiserror::Error)]
pub enum Unprepared {
    #[error(transparent)]
    Image(#[from] ImageRefused),
    #[error(transparent)]
    File(#[from] FileError),
    #[error(transparent)]
    Objects(#[from] ObjectError),
}

/// A file that will be added to a record, still without its image.
#[derive(Clone)]
pub struct AcceptedFile {
    id: Uuid,
    at: DateTime<Utc>,
    engine: ObjectService,
    target: FileTarget,
    held: Map<String, Value>,
    replaces: Option<Uuid>,
    context: MutationContext,
}

impl AcceptedFile {
    /// The id the file will have.
    pub fn id(&self) -> Uuid {
        self.id
    }

    /// When it was added or signed.
    pub fn at(&self) -> DateTime<Utc> {
        self.at
    }

    /// The image on its way to the field, with nothing written yet.
    pub fn with_image(
        self,
        files: &RecordFiles,
        image: CleanImage,
    ) -> Result<FileSave, Unprepared> {
        if self.target.kind != image.kind {
            return Err(ImageRefused.into());
        }
        let mut held = self.held;
        held.insert("width".into(), json!(image.width));
        held.insert("height".into(), json!(image.height));
        held.insert("type".into(), json!(media_type(self.target.kind)));
        let pending = files
            .prepare_as(
                self.id,
                self.target.record_id,
                self.target.field_id,
                image.original,
                image.preview,
            )?
            .added_at(self.at);
        Ok(FileSave {
            pending,
            add: AddFile {
                engine: self.engine,
                target: self.target,
                held,
                replaces: self.replaces,
                context: self.context,
                run: Run::default(),
            },
        })
    }
}

/// A file being added to a record, with all it takes to try again. While it
/// exists the sweep leaves its file alone, and dropping it gives the image
/// up, so its owner keeps it until [`Self::save`] answers anything but
/// [`Unsaved::Kept`].
#[derive(Debug)]
pub struct FileSave {
    pending: PendingFile,
    add: AddFile,
}

impl FileSave {
    pub fn id(&self) -> Uuid {
        self.pending.id()
    }

    /// Saves it, the first time and after [`Unsaved::Kept`].
    pub async fn save(&mut self, files: &RecordFiles) -> Result<RecordFile, Unsaved> {
        let saved = files.save(&mut self.pending, &mut self.add).await;
        let run = std::mem::take(&mut self.add.run);
        if let Err(Unsaved::Refused(_)) = saved {
            // Written apart, once the save's own transaction is over.
            let _ = self
                .add
                .engine
                .keep_failed_runs(run, Err::<(), _>(ObjectError::Invariant))
                .await;
        }
        saved
    }
}

/// Adds the reference to the record, in the transaction that adds the file.
struct AddFile {
    engine: ObjectService,
    target: FileTarget,
    /// What the reference says besides the file's own row.
    held: Map<String, Value>,
    replaces: Option<Uuid>,
    context: MutationContext,
    run: Run,
}

impl std::fmt::Debug for AddFile {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("AddFile").finish_non_exhaustive()
    }
}

#[async_trait]
impl AttachFile for AddFile {
    async fn attach(
        &mut self,
        tx: &mut dyn ObjectTx,
        file: &RecordFile,
    ) -> Result<(), ObjectError> {
        self.run = Run::default();
        let target = &self.target;
        let found = self
            .engine
            .file_field(
                tx,
                (&target.object, &target.record, &target.field),
                Need::Change,
            )
            .await?;
        // The same names can have come to mean others meanwhile.
        if found.record.id != file.record_id
            || found.field.id != file.field_id
            || found.field.field_type != target.kind
        {
            return Err(ObjectError::NotFound);
        }
        let mut reference = self.held.clone();
        reference.insert("id".into(), json!(file.id));
        reference.insert("sha256".into(), json!(file.sha256));
        reference.insert("bytes".into(), json!(file.bytes));
        let value = if target.kind == FieldType::Signature {
            let held = file_values::references(found.record.values.get(&found.field.api_name))
                .first()
                .and_then(|held| file_values::file_id(held));
            // Replacing one is an act of its own, which the member was asked
            // about: never what a second tap or a late retry does.
            if held != self.replaces {
                return Err(ObjectError::Conflict(SIGNATURE_CHANGED));
            }
            reference.insert("version".into(), json!(found.record.version + 1));
            Value::Object(reference)
        } else {
            with_photo(&found.field, &found.record, Value::Object(reference))?
        };
        self.engine
            .write_files(tx, &found, value, self.context, &mut self.run)
            .await?;
        Ok(())
    }
}
