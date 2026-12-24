//! The workspace's one recycle bin: every deleted record the caller may see,
//! across objects (ADR 0056 §3).
//!
//! **Who sees what.** A deleted record is seen by whoever could read it were
//! it live: object permission, then ownership, the reporting line and
//! shares. Having deleted it gives nothing. A detail follows its master,
//! also while the master is in the bin; elsewhere a detail of a deleted
//! master is hidden ([`ObjectService::rights_on`]), and this rule is used
//! here only.
//!
//! **Nothing hints at the rest.** The store finds rows from what the caller
//! can see ([`crate::query::bin`]), so no page is short, no cursor names a
//! hidden row and no search says it passed over one. There is no total, the
//! types are those with a row to show, and linked records are counted only
//! where the caller may read them.

use crate::query::bin::{BinKey, BinPlan, BinScope, BinSort};
use crate::recycle_bin::RECYCLE_BIN_RETENTION;
use crate::service::{ObjectService, LIST_LIMIT_DEFAULT, LIST_LIMIT_MAX};
use crate::store::{BinMaster, BinRecord};
use crate::values::name_key;
use crate::{
    sharing, FieldDefinition, ObjectAccess, ObjectDefinition, ObjectError, ObjectTx, RecordRights,
    Visibility, RECORDS_MODIFY_ALL_PERMISSION,
};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use chrono::{DateTime, SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

/// Visible rows one search request looks through before it answers what it
/// found and a cursor to carry on from.
pub const BIN_SEARCH_WINDOW: u32 = 5_000;
/// As for a list of records.
const SEARCH_LENGTH_MAX: usize = 100;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BinRequest {
    /// Records of one object only, by its API name.
    pub object: Option<String>,
    /// Text in the name.
    pub search: Option<String>,
    /// Only what the caller deleted.
    pub deleted_by_me: bool,
    pub sort: BinSort,
    pub cursor: Option<String>,
    pub limit: Option<u16>,
}

/// How long a record is kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kept {
    Until(DateTime<Utc>),
    /// A workspace kept only on a device has no removal date yet (ADR 0055
    /// §5), so nothing is removed.
    NoDateYet,
    /// It is tied to records of a feature turned off, so it stays until that
    /// is on again. `told` for members who may change every record; nobody
    /// else learns why there is no day (ADR 0056 §7).
    FeatureOff {
        told: bool,
    },
}

/// A master of the record that is in the bin too, so the record cannot come
/// back alone (ADR 0056 §4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BelongsTo {
    /// The one the caller may restore, and then the record with it.
    Restorable {
        public_id: String,
        object: String,
        label: String,
        name: String,
        version: i64,
    },
    /// Something the caller may not read or restore: nothing more is said.
    Unnamed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BinRow {
    pub public_id: String,
    /// The object's API name.
    pub object: String,
    pub label: String,
    pub name: String,
    pub version: i64,
    pub deleted_at: DateTime<Utc>,
    pub deleted_by: Option<Uuid>,
    pub kept: Kept,
    /// Whether the caller may restore it now, by itself.
    pub can_restore: bool,
    /// Records deleted with it and listed under it, of those the caller
    /// may read.
    pub linked: i64,
    pub belongs_to: Option<BelongsTo>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BinPage {
    pub rows: Vec<BinRow>,
    /// Where the next page starts. A search can answer a cursor with fewer
    /// rows than asked for, or none: it has looked through
    /// [`BIN_SEARCH_WINDOW`] rows and there are more.
    pub next_cursor: Option<String>,
}

/// An object with a row in the bin that the caller sees.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BinType {
    pub object: String,
    pub label: String,
    pub plural_label: String,
}

#[derive(Serialize, Deserialize)]
struct Token {
    s: String,
    v: String,
    i: Uuid,
}

fn sort_code(sort: BinSort) -> &'static str {
    match sort {
        BinSort::Latest => "-deleted_at",
        BinSort::Oldest => "deleted_at",
        BinSort::Name => "name",
    }
}

fn invalid_cursor() -> ObjectError {
    ObjectError::invalid("cursor", "records.cursor_invalid", "start the list again")
}

/// The place of a row the caller sees.
fn cursor(sort: BinSort, row: &BinRecord) -> String {
    let token = Token {
        s: sort_code(sort).into(),
        v: match sort {
            BinSort::Name => row.name_key.clone(),
            BinSort::Latest | BinSort::Oldest => {
                row.deleted_at.to_rfc3339_opts(SecondsFormat::Micros, true)
            }
        },
        i: row.id,
    };
    URL_SAFE_NO_PAD.encode(serde_json::to_vec(&token).unwrap_or_default())
}

fn parse_cursor(sort: BinSort, text: &str) -> Result<(BinKey, Uuid), ObjectError> {
    let bytes = URL_SAFE_NO_PAD.decode(text).map_err(|_| invalid_cursor())?;
    let token: Token = serde_json::from_slice(&bytes).map_err(|_| invalid_cursor())?;
    if token.s != sort_code(sort) || token.v.contains('\0') {
        return Err(invalid_cursor());
    }
    let key = match sort {
        BinSort::Name => BinKey::Name(token.v),
        BinSort::Latest | BinSort::Oldest => BinKey::Time(
            DateTime::parse_from_rfc3339(&token.v)
                .map_err(|_| invalid_cursor())?
                .with_timezone(&Utc),
        ),
    };
    Ok((key, token.i))
}

/// The objects in service that the caller reads records of, each with the
/// rule for its records.
struct Readable {
    objects: BTreeMap<Uuid, ObjectDefinition>,
    /// `None` when every record is visible; the master object with the rule
    /// of a detail.
    rules: BTreeMap<Uuid, Option<(Visibility, Option<Uuid>)>>,
    /// Whether these are all the objects in service.
    all: bool,
}

impl Readable {
    /// The scope of `only`, or of every object.
    fn scope(&self, service: &ObjectService, only: Option<Uuid>) -> BinScope {
        let mut scope = BinScope {
            user_id: service.caller().user_id(),
            role_ids: service.caller().role_ids().to_vec(),
            ..BinScope::default()
        };
        for (object, rule) in &self.rules {
            if only.is_some_and(|only| only != *object) {
                continue;
            }
            match rule {
                None => scope.open.push(*object),
                Some((rule, master)) => {
                    let group = scope.groups.entry(rule.owners.clone()).or_default();
                    match (rule.master, master) {
                        (Some(field), Some(master)) => {
                            group.fields.push(field);
                            if !group.masters.contains(master) {
                                group.masters.push(*master);
                            }
                        }
                        _ => group.objects.push(*object),
                    }
                }
            }
        }
        scope.everything = self.all && only.is_none() && scope.groups.is_empty();
        scope
    }
}

impl ObjectService {
    async fn bin_readable(
        &self,
        tx: &mut dyn ObjectTx,
        access: &ObjectAccess,
    ) -> Result<Readable, ObjectError> {
        let mut found = Readable {
            objects: BTreeMap::new(),
            rules: BTreeMap::new(),
            all: true,
        };
        for object in tx.list_objects().await? {
            if !object.is_active() {
                continue;
            }
            let flags = access.for_object(object.id);
            if !flags.read {
                found.all = false;
                continue;
            }
            let rule = if flags.view_all {
                None
            } else if access.is_detail(object.id) {
                // Only the full definition says which master governs it.
                let object = tx
                    .object_by_id(object.id)
                    .await?
                    .ok_or(ObjectError::Invariant)?;
                let master = object
                    .primary_master()
                    .and_then(|field| field.reference_object_id);
                self.visibility_of(tx, access, &object)
                    .await?
                    .map(|rule| (rule, master))
            } else {
                sharing::visibility(self.caller(), flags, &object).map(|rule| (rule, None))
            };
            found.rules.insert(object.id, rule);
            found.objects.insert(object.id, object);
        }
        Ok(found)
    }

    /// The types to filter the bin by: those with a row the caller sees, by
    /// label.
    pub async fn bin_types(&self) -> Result<Vec<BinType>, ObjectError> {
        let mut tx = self.begin_read().await?;
        let access = self.access(tx.as_mut()).await?;
        let readable = self.bin_readable(tx.as_mut(), &access).await?;
        let scope = readable.scope(self, None);
        if scope.is_empty() {
            return Ok(Vec::new());
        }
        let mut types: Vec<BinType> = tx
            .bin_types(&scope)
            .await?
            .iter()
            .filter_map(|id| readable.objects.get(id))
            .map(|object| BinType {
                object: object.api_name.clone(),
                label: object.label.clone(),
                plural_label: object.plural_label.clone(),
            })
            .collect();
        types.sort_by(|one, other| {
            (name_key(&one.plural_label), &one.object)
                .cmp(&(name_key(&other.plural_label), &other.object))
        });
        Ok(types)
    }

    /// A page of the bin. A type the caller cannot read, that does not
    /// exist, is out of service or belongs to another workspace is
    /// [`ObjectError::NotFound`] alike.
    pub async fn bin_records(&self, request: BinRequest) -> Result<BinPage, ObjectError> {
        let limit = request.limit.unwrap_or(LIST_LIMIT_DEFAULT);
        if !(1..=LIST_LIMIT_MAX).contains(&limit) {
            return Err(ObjectError::invalid(
                "limit",
                "records.limit_invalid",
                format!("use 1 to {LIST_LIMIT_MAX}"),
            ));
        }
        let after = match request.cursor.as_deref() {
            None | Some("") => None,
            Some(text) => Some(parse_cursor(request.sort, text)?),
        };
        let search = request
            .search
            .as_deref()
            .map(name_key)
            .filter(|term| !term.is_empty());
        if search
            .as_ref()
            .is_some_and(|term| term.chars().count() > SEARCH_LENGTH_MAX)
        {
            return Err(ObjectError::invalid(
                "search",
                "records.search_too_long",
                format!("search with at most {SEARCH_LENGTH_MAX} characters"),
            ));
        }
        if search.as_ref().is_some_and(|term| term.contains('\0')) {
            return Ok(BinPage::default());
        }
        let limit = u32::from(limit);
        let mut tx = self.begin_read().await?;
        let access = self.access(tx.as_mut()).await?;
        let readable = self.bin_readable(tx.as_mut(), &access).await?;
        let only = match request.object.as_deref() {
            None => None,
            Some(name) => Some(
                readable
                    .objects
                    .values()
                    .find(|object| object.api_name == name)
                    .ok_or(ObjectError::NotFound)?
                    .id,
            ),
        };
        let scope = readable.scope(self, only);
        if scope.is_empty() {
            return Ok(BinPage::default());
        }
        let window = match &search {
            Some(_) => BIN_SEARCH_WINDOW.max(limit),
            None => limit,
        };
        let plan = BinPlan {
            scope,
            seen: readable.scope(self, None),
            deleted_by: request.deleted_by_me.then(|| self.caller().user_id()),
            search,
            sort: request.sort,
            after,
            limit,
            window,
        };
        let read = tx.bin_page(&plan).await?;
        let found: Vec<&BinRecord> = read.iter().filter(|row| row.matches).collect();
        let shown = &found[..found.len().min(limit as usize)];
        // Always the place of a row the caller sees: the last one shown, or
        // the last the search looked at.
        let next_cursor = if found.len() > shown.len() {
            shown.last().copied()
        } else {
            read.last()
                .filter(|row| row.more && row.place == i64::from(window))
        }
        .map(|row| cursor(request.sort, row));
        let rows = self
            .bin_rows(tx.as_mut(), &access, &readable, shown)
            .await?;
        Ok(BinPage { rows, next_cursor })
    }

    /// What the page says of each record, read for all of them at once.
    async fn bin_rows(
        &self,
        tx: &mut dyn ObjectTx,
        access: &ObjectAccess,
        readable: &Readable,
        records: &[&BinRecord],
    ) -> Result<Vec<BinRow>, ObjectError> {
        if records.is_empty() {
            return Ok(Vec::new());
        }
        let ids: Vec<Uuid> = records.iter().map(|record| record.id).collect();
        // Linked records are of any object, whatever type was asked for.
        let scope = readable.scope(self, None);
        let linked = tx.bin_linked(&scope, &ids).await?;

        let mut definitions: BTreeMap<Uuid, ObjectDefinition> = BTreeMap::new();
        let mut fields = Vec::new();
        for id in records
            .iter()
            .map(|record| record.object_id)
            .filter(|id| access.is_detail(*id))
            .collect::<BTreeSet<Uuid>>()
        {
            let object = tx.object_by_id(id).await?.ok_or(ObjectError::Invariant)?;
            fields.extend(object.masters().iter().map(|field| field.id));
            definitions.insert(id, object);
        }
        let mut masters: BTreeMap<Uuid, Vec<BinMaster>> = BTreeMap::new();
        if !fields.is_empty() {
            for master in tx.bin_masters(&scope, &ids, &fields).await? {
                if let std::collections::btree_map::Entry::Vacant(entry) =
                    definitions.entry(master.object_id)
                {
                    let object = tx
                        .object_by_id(master.object_id)
                        .await?
                        .ok_or(ObjectError::Invariant)?;
                    entry.insert(object);
                }
                masters.entry(master.record_id).or_default().push(master);
            }
        }

        let mut held = BTreeSet::new();
        if tx.hides_objects().await? {
            Self::hold_newly_hidden(tx, &ids, &mut held).await?;
        }
        let own_bin = self.own_bin().is_some();
        let removes_from = if own_bin {
            tx.removal_state()
                .await?
                .and_then(|state| state.removes_from)
        } else {
            None
        };

        records
            .iter()
            .map(|record| {
                let summary = readable
                    .objects
                    .get(&record.object_id)
                    .ok_or(ObjectError::Invariant)?;
                let none = Vec::new();
                let (can_restore, belongs_to) = self.bin_restore(
                    access,
                    definitions.get(&record.object_id).unwrap_or(summary),
                    record,
                    masters.get(&record.id).unwrap_or(&none),
                    &definitions,
                );
                let due = record.deleted_at + RECYCLE_BIN_RETENTION;
                let kept = if held.contains(&record.id) {
                    Kept::FeatureOff {
                        told: self.caller().has(RECORDS_MODIFY_ALL_PERMISSION),
                    }
                } else if !own_bin {
                    Kept::Until(due)
                } else {
                    removes_from.map_or(Kept::NoDateYet, |date| Kept::Until(due.max(date)))
                };
                Ok(BinRow {
                    public_id: record.public_id.clone(),
                    object: summary.api_name.clone(),
                    label: summary.label.clone(),
                    name: record.name.clone(),
                    version: record.version,
                    deleted_at: record.deleted_at,
                    deleted_by: record.deleted_by,
                    kept,
                    can_restore,
                    linked: linked.get(&record.id).copied().unwrap_or(0),
                    belongs_to,
                })
            })
            .collect()
    }

    /// Whether the caller may restore the record by itself, and what it
    /// belongs to that is in the bin.
    fn bin_restore(
        &self,
        access: &ObjectAccess,
        object: &ObjectDefinition,
        record: &BinRecord,
        masters: &[BinMaster],
        definitions: &BTreeMap<Uuid, ObjectDefinition>,
    ) -> (bool, Option<BelongsTo>) {
        let flags = access.for_object(object.id);
        let rights_on_master = |master: &BinMaster| match definitions.get(&master.object_id) {
            Some(object) => sharing::rights(
                self.caller(),
                access.for_object(object.id),
                object,
                master.owner_id,
                master.share,
            ),
            None => RecordRights::default(),
        };
        let fields = object.masters();
        let Some(primary) = fields.first() else {
            let rights = sharing::rights(self.caller(), flags, object, record.owner_id, None);
            return (rights.delete, None);
        };
        let through =
            |field: &FieldDefinition| masters.iter().find(|master| master.field_id == field.id);
        // The rights it would have with its masters back.
        let deletes = sharing::detail_rights(
            flags,
            through(primary).map(rights_on_master).unwrap_or_default(),
        )
        .delete;
        let missing: Vec<(&FieldDefinition, Option<&BinMaster>)> = fields
            .iter()
            .map(|field| (*field, through(field)))
            .filter(|(_, master)| master.is_none_or(|master| master.deleted_at.is_some()))
            .collect();
        let [(field, master)] = missing[..] else {
            // With two of them deleted, restoring one does not bring it back.
            return match missing.is_empty() {
                true => (deletes, None),
                false => (false, Some(BelongsTo::Unnamed)),
            };
        };
        let named = master
            .filter(|_| deletes && access.field(field).read)
            .and_then(|master| {
                let object = definitions
                    .get(&master.object_id)
                    .filter(|object| object.is_active())?;
                let rights = rights_on_master(master);
                (rights.read && rights.delete).then(|| BelongsTo::Restorable {
                    public_id: master.public_id.clone(),
                    object: object.api_name.clone(),
                    label: object.label.clone(),
                    name: master.name.clone(),
                    version: master.version,
                })
            });
        (false, Some(named.unwrap_or(BelongsTo::Unnamed)))
    }
}
