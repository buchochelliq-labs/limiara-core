//! Deleting for good from the workspace's recycle bin, and emptying it (ADR
//! 0056 §5).
//!
//! **Who.** Members holding `records.modify_all`, there themselves
//! ([`crate::ObjectCaller::in_person`]): at the web app, or on a phone in
//! the workspace kept only there. An API client, a synced device's token, an
//! assistant or a job is refused whatever the member it acts for holds.
//!
//! **Only what was shown.** A record goes at the version the member saw and
//! with no more linked records than they were told of; the bin is emptied up
//! to the moment the question was asked, of the very records it counted.
//! Everything else stays, and the answer says so.
//!
//! What goes, and how, is the purge's ([`crate::recycle_bin`]): this module
//! chooses the records and names the member.

use crate::recycle_bin::{ClaimedRecords, Removal, Taken, PURGE_BATCH};
use crate::service::{MutationContext, ObjectService};
use crate::store::BinEntry;
use crate::{
    ObjectDefinition, ObjectError, ObjectTx, PurgeRun, Record, RECORDS_MODIFY_ALL_PERMISSION,
};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use chrono::{DateTime, SubsecRound, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

/// The audit action of both, once for each transaction that removed records.
pub const DELETED_FOR_GOOD_ACTION: &str = "records.recycle_bin.deleted_for_good";
/// The caller is not a member who is there themselves.
pub const BIN_IN_PERSON_ONLY: &str = "recycle_bin.in_person_only";
/// The bin no longer holds what the question said: ask it again.
pub const BIN_CHANGED: &str = "recycle_bin.changed";
/// Records one request names at most.
pub const BIN_DELETE_MAX: usize = 100;
/// Records looked at in one read while emptying.
const WINDOW: u32 = 500;
/// Such reads in one batch, so that a bin full of records that stay keeps no
/// transaction open for long.
const WINDOWS: u32 = 10;
/// Attempts at a transaction the database gave up on because another change
/// held what it needed.
const ATTEMPTS: u32 = 3;

/// A record of the bin, as the member saw it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BinChoice {
    /// The object's API name.
    pub object: String,
    pub public_id: String,
    pub version: i64,
}

/// A record to delete for good.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BinDeletion {
    pub record: BinChoice,
    /// The linked records the member was told go with it.
    pub linked: i64,
}

/// Why a record stays in the bin, or was not found there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum BinStays {
    /// Unknown, of another type or workspace, or gone for good already.
    NotFound,
    /// Restored meanwhile.
    Restored,
    /// Not as the member saw it: restored and deleted again, for one.
    VersionConflict,
    /// More linked records would go than the member was told of, or one of
    /// them is in use again.
    LinkedChanged,
    /// Tied to records of a feature that is turned off (ADR 0056 §7).
    FeatureOff,
    /// The store could not do it now; asking again is safe.
    Unavailable,
}

impl BinStays {
    /// The stable code.
    pub fn code(self) -> &'static str {
        match self {
            Self::NotFound => "resource.unavailable",
            Self::Restored => "recycle_bin.restored",
            Self::VersionConflict => "records.version_conflict",
            Self::LinkedChanged => "recycle_bin.linked_changed",
            Self::FeatureOff => "recycle_bin.feature_off",
            Self::Unavailable => "platform.unavailable",
        }
    }
}

/// What the question before deleting for good says.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BinDeletionQuestion {
    /// For each record asked about, how many linked ones go with it, or why
    /// it would stay.
    pub records: Vec<Result<i64, BinStays>>,
    /// Linked records that go in all: each once, and none that was itself
    /// asked about.
    pub linked: i64,
}

/// What deleting for good did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BinDeleted {
    /// For each record named, how many linked ones went with it, or why it
    /// stays.
    pub records: Vec<Result<i64, BinStays>>,
    /// Every record that went, linked ones included.
    pub deleted: u64,
}

/// What the question before emptying the bin says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BinContents {
    /// Records deleted from this moment on stay.
    pub cutoff: DateTime<Utc>,
    pub counts: BinCounts,
    /// Stands for the records counted as going, each at its version. It is
    /// a digest that includes their internal ids, which hold random bits and
    /// which no answer lists, so it tells nobody more than the counts do.
    pub fingerprint: String,
}

/// The records in the bin before a moment.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BinCounts {
    /// Those emptying removes.
    pub going: i64,
    /// Of those, the ones in the bin with their master, so without a row.
    pub linked: i64,
    /// Of those, the ones of a deleted object, which cannot be restored.
    pub unrestorable: i64,
    /// Those that stay, being of a feature that is turned off or tied to it.
    pub staying: i64,
}

/// One request to empty the bin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BinBatch {
    /// As the question gave it.
    pub cutoff: DateTime<Utc>,
    /// How many records the member was told go, or after the first batch how
    /// many the last one said remain.
    pub count: i64,
    /// As the question gave it, for the first batch, which is refused
    /// without it. A later one goes by its cursor alone.
    pub fingerprint: Option<String>,
    /// Where the last batch stopped, and what it left; `None` for the first.
    pub cursor: Option<String>,
}

/// What one batch did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BinEmptied {
    pub deleted: u64,
    /// Records it passed over because of a feature that is turned off.
    pub feature_off: u64,
    /// Records still to go, before the cut-off.
    pub remaining: i64,
    /// Where the next batch starts; `None` when this was the last.
    pub next_cursor: Option<String>,
}

/// The place in the bin of the last record a batch looked at, and the
/// fingerprint of the records it left to go.
#[derive(Serialize, Deserialize)]
struct Token {
    t: DateTime<Utc>,
    i: Uuid,
    f: String,
}

type Position = (DateTime<Utc>, Uuid);

fn cursor((t, i): Position, f: String) -> String {
    URL_SAFE_NO_PAD.encode(serde_json::to_vec(&Token { t, i, f }).unwrap_or_default())
}

/// Reads a cursor for a batch before `cutoff`. Every record it can name was
/// deleted before that, and none before 1970.
fn parse_cursor(text: &str, cutoff: DateTime<Utc>) -> Result<(Position, String), ObjectError> {
    URL_SAFE_NO_PAD
        .decode(text)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Token>(&bytes).ok())
        .filter(|token| (DateTime::UNIX_EPOCH..cutoff).contains(&token.t))
        .map(|token| ((token.t, token.i), token.f))
        .ok_or_else(|| {
            ObjectError::invalid("cursor", "records.cursor_invalid", "ask to empty it again")
        })
}

/// The records emptying removes, each with the version it was counted at.
type Counted = BTreeMap<Uuid, i64>;

fn going(contents: &[BinEntry]) -> Counted {
    contents
        .iter()
        .filter(|entry| !entry.kept)
        .map(|entry| (entry.id, entry.version))
        .collect()
}

/// Stands for exactly these records at these versions, deleted before
/// `cutoff` in this workspace.
fn fingerprint(tenant: Uuid, cutoff: DateTime<Utc>, counted: &Counted) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"recycle-bin-going-v1");
    hasher.update(tenant.as_bytes());
    hasher.update(cutoff.timestamp_micros().to_be_bytes());
    for (id, version) in counted {
        hasher.update(id.as_bytes());
        hasher.update(version.to_be_bytes());
    }
    URL_SAFE_NO_PAD.encode(hasher.finalize())
}

fn invalid(detail: &str) -> ObjectError {
    ObjectError::invalid("records", "recycle_bin.records_invalid", detail)
}

fn check_choices<'a>(
    records: impl ExactSizeIterator<Item = &'a BinChoice>,
) -> Result<(), ObjectError> {
    let count = records.len();
    if !(1..=BIN_DELETE_MAX).contains(&count) {
        return Err(invalid(&format!("name 1 to {BIN_DELETE_MAX} records")));
    }
    let named: BTreeSet<&str> = records.map(|record| record.public_id.as_str()).collect();
    if named.len() != count {
        return Err(invalid("name each record once"));
    }
    Ok(())
}

/// Whether the transaction gave way to another change and may be tried
/// again: it was rolled back whole.
fn gave_way(error: &ObjectError) -> bool {
    match error {
        ObjectError::VersionConflict => true,
        ObjectError::Database(error) => error
            .as_database_error()
            .and_then(|error| error.code())
            // PostgreSQL's deadlock and serialisation failures.
            .is_some_and(|code| matches!(code.as_ref(), "40P01" | "40001")),
        _ => false,
    }
}

/// What earlier transactions of one request did to records it still has to
/// come to.
#[derive(Default)]
struct Earlier {
    /// Public ids of the records that went.
    gone: BTreeSet<String>,
    /// Records that lost a link to one of those: the version each was at,
    /// and the one the engine left it at.
    edited: BTreeMap<(Uuid, i64), i64>,
    /// Public ids of the records the answer says stay.
    stayed: BTreeSet<String>,
}

impl Earlier {
    /// The version a record shown at `version` has now, if nothing but this
    /// request changed it.
    fn version(&self, record: Uuid, mut version: i64) -> i64 {
        while let Some(after) = self.edited.get(&(record, version)) {
            version = *after;
        }
        version
    }
}

/// A record found in the bin as the member saw it, or why not.
type Found = Result<Record, BinStays>;

impl ObjectService {
    /// Refuses anyone but a member who may change every record and is there
    /// themselves. On a synced phone nobody may: the server decides (ADR
    /// 0056 §8).
    fn deletes_for_good(&self) -> Result<(), ObjectError> {
        if self.is_replica() {
            return Err(ObjectError::Conflict("sync.server_only"));
        }
        if !self.caller().is_in_person() || self.marks_an_assistant() {
            return Err(ObjectError::Conflict(BIN_IN_PERSON_ONLY));
        }
        if !self.caller().has(RECORDS_MODIFY_ALL_PERMISSION) {
            return Err(ObjectError::PermissionDenied);
        }
        Ok(())
    }

    fn removal(&self, context: &MutationContext, evidence: Value) -> Removal {
        Removal {
            correlation_id: context.correlation_id,
            causation_id: context.causation_id,
            actor: self.caller().actor(),
            action: DELETED_FOR_GOOD_ACTION,
            count: "deleted",
            source: self.source(*context),
            at: self.stamp_time().trunc_subsecs(6),
            evidence,
        }
    }

    async fn find_in_bin(
        tx: &mut dyn ObjectTx,
        choice: &BinChoice,
        earlier: &Earlier,
    ) -> Result<Found, ObjectError> {
        let Some(object) = tx
            .object_by_api_name(&choice.object)
            .await?
            .filter(ObjectDefinition::is_active)
        else {
            return Ok(Err(BinStays::NotFound));
        };
        let Some(record) = tx.record(object.id, &choice.public_id).await? else {
            return Ok(Err(BinStays::NotFound));
        };
        Ok(as_shown(record, choice, earlier))
    }

    /// Those of `ids` that a turned-off plugin keeps in the bin.
    async fn held_now(
        tx: &mut dyn ObjectTx,
        ids: &[Uuid],
        held: &mut BTreeSet<Uuid>,
    ) -> Result<(), ObjectError> {
        if !ids.is_empty() && tx.hides_objects().await? {
            Self::hold_newly_hidden(tx, ids, held).await?;
        }
        Ok(())
    }

    /// What deleting `records` for good would take.
    pub async fn ask_to_delete_from_bin(
        &self,
        records: &[BinChoice],
    ) -> Result<BinDeletionQuestion, ObjectError> {
        self.deletes_for_good()?;
        check_choices(records.iter())?;
        let mut tx = self.begin_read().await?;
        let earlier = Earlier::default();
        let mut found = Vec::with_capacity(records.len());
        for choice in records {
            found.push(Self::find_in_bin(tx.as_mut(), choice, &earlier).await?);
        }
        let ids: Vec<Uuid> = found.iter().flatten().map(|record| record.id).collect();
        let mut held = BTreeSet::new();
        Self::held_now(tx.as_mut(), &ids, &mut held).await?;
        let mut details: BTreeMap<Uuid, BTreeSet<Uuid>> = BTreeMap::new();
        for tie in tx.bin_details(&ids).await? {
            details.entry(tie.master).or_default().insert(tie.detail);
        }
        // One that would stay does not go with its master either.
        let mut staying: BTreeSet<Uuid> = BTreeSet::new();
        for (choice, found) in records.iter().zip(&found) {
            if found.is_err() {
                let record = tx.record_by_public_id(&choice.public_id).await?;
                staying.extend(record.map(|record| record.id));
            }
        }
        let mut linked: BTreeSet<Uuid> = BTreeSet::new();
        let records = found
            .into_iter()
            .map(|found| {
                let id = found?.id;
                if held.contains(&id) {
                    return Err(BinStays::FeatureOff);
                }
                let own = details.get(&id);
                if own.is_some_and(|own| !own.is_disjoint(&staying)) {
                    return Err(BinStays::LinkedChanged);
                }
                linked.extend(own.into_iter().flatten());
                Ok(own.map_or(0, |own| own.len() as i64))
            })
            .collect::<Vec<_>>();
        let chosen: BTreeSet<Uuid> = ids.into_iter().collect();
        Ok(BinDeletionQuestion {
            records,
            linked: linked.difference(&chosen).count() as i64,
        })
    }

    /// Deletes records in the bin for good, each with its details in a
    /// transaction of its own, so that one that stays stops no other. Asking
    /// again is safe: what went is not found, and nothing more happens.
    pub async fn delete_from_bin(
        &self,
        records: &[BinDeletion],
        context: MutationContext,
    ) -> Result<BinDeleted, ObjectError> {
        self.deletes_for_good()?;
        check_choices(records.iter().map(|deletion| &deletion.record))?;
        if records.iter().any(|deletion| deletion.linked < 0) {
            return Err(invalid("give the linked records the question counted"));
        }
        let chosen: BTreeMap<&str, &BinChoice> = records
            .iter()
            .map(|deletion| (deletion.record.public_id.as_str(), &deletion.record))
            .collect();
        let mut earlier = Earlier::default();
        let mut done = BinDeleted::default();
        for deletion in records {
            let mut attempt = 1;
            let result = loop {
                match self
                    .delete_one(deletion, &chosen, &context, &mut earlier)
                    .await
                {
                    Err(error) if attempt < ATTEMPTS && gave_way(&error) => attempt += 1,
                    result => break result,
                }
            };
            match result {
                Ok(Ok(went)) => {
                    done.deleted += went;
                    // One that went with another before it had none left.
                    done.records
                        .push(Ok(i64::try_from(went.saturating_sub(1)).unwrap_or(i64::MAX)));
                }
                Ok(Err(stays)) => {
                    earlier.stayed.insert(deletion.record.public_id.clone());
                    done.records.push(Err(stays));
                }
                // What went before has gone, and the answer must say so. The
                // rest is not tried against a store that is failing.
                Err(error) if done.deleted > 0 => {
                    tracing::warn!(%error, "deleting for good stopped");
                    done.records
                        .resize(records.len(), Err(BinStays::Unavailable));
                    break;
                }
                Err(error) => return Err(error),
            }
        }
        Ok(done)
    }

    /// One record and its details, in one transaction. Returns how many
    /// records went, none when it had gone earlier in the same request.
    async fn delete_one(
        &self,
        deletion: &BinDeletion,
        chosen: &BTreeMap<&str, &BinChoice>,
        context: &MutationContext,
        earlier: &mut Earlier,
    ) -> Result<Result<u64, BinStays>, ObjectError> {
        let choice = &deletion.record;
        if earlier.gone.contains(&choice.public_id) {
            return Ok(Ok(0));
        }
        let mut tx = self.begin().await?;
        let id = match Self::find_in_bin(tx.as_mut(), choice, earlier).await? {
            Ok(record) => record.id,
            Err(stays) => return Ok(Err(stays)),
        };
        let mut claimed = ClaimedRecords::default();
        let Some(taken) = claimed.claim(tx.as_mut(), id, None, None).await? else {
            // Restored, or removed for good, since it was read.
            return Ok(Err(tx
                .record_by_id(id)
                .await?
                .map_or(BinStays::NotFound, |_| BinStays::Restored)));
        };
        // Held now, so this is what goes.
        let Taken {
            records, barred, ..
        } = &taken;
        if let Some(record) = records.first() {
            if let Err(stays) = as_shown(record.clone(), choice, earlier) {
                return Ok(Err(stays));
            }
        }
        let mut held = BTreeSet::new();
        Self::held_now(tx.as_mut(), &[id], &mut held).await?;
        if held.contains(&id) {
            return Ok(Err(BinStays::FeatureOff));
        }
        let linked = records.len().saturating_sub(1);
        if *barred || i64::try_from(linked).map_or(true, |linked| linked > deletion.linked) {
            return Ok(Err(BinStays::LinkedChanged));
        }
        // A detail chosen as well goes as the member saw it, or not at all:
        // the answer has said that it stays, or is about to.
        for detail in records.iter().skip(1) {
            let Some(choice) = chosen.get(detail.public_id.as_str()) else {
                continue;
            };
            if earlier.stayed.contains(&detail.public_id)
                || Self::find_in_bin(tx.as_mut(), choice, earlier)
                    .await?
                    .is_err()
            {
                return Ok(Err(BinStays::LinkedChanged));
            }
        }
        let gone: Vec<String> = records
            .iter()
            .map(|record| record.public_id.clone())
            .collect();
        claimed.add(taken);
        let removal = self.removal(context, json!({"emptied": false, "linked": linked}));
        let removed = self
            .remove_claimed(tx.as_mut(), &mut claimed, *context, removal)
            .await?;
        tx.commit().await?;
        earlier.gone.extend(gone);
        for (record, before, after) in removed.edited {
            earlier.edited.insert((record, before), after);
        }
        Ok(Ok(removed.records))
    }

    /// The cut-off and the counts for the question before emptying. The
    /// moment is this engine's: a phone-only workspace's own clock, which
    /// also stamped its deletions.
    pub async fn ask_to_empty_bin(&self) -> Result<BinContents, ObjectError> {
        self.deletes_for_good()?;
        let cutoff = self.stamp_time().trunc_subsecs(6);
        let mut tx = self.begin_read().await?;
        let contents = tx.bin_contents(cutoff).await?;
        let mut counts = BinCounts::default();
        for entry in &contents {
            if entry.kept {
                counts.staying += 1;
                continue;
            }
            counts.going += 1;
            if !entry.active {
                counts.unrestorable += 1;
            } else if entry.linked {
                counts.linked += 1;
            }
        }
        Ok(BinContents {
            cutoff,
            counts,
            fingerprint: fingerprint(self.caller().tenant_id(), cutoff, &going(&contents)),
        })
    }

    /// Removes the next batch, in one transaction: about [`PURGE_BATCH`]
    /// records, more when the last of them has many details. Refused with
    /// [`BIN_CHANGED`], and nothing removed, when the bin does not hold
    /// exactly what the member was told of: the records the question counted
    /// at first, and those the last batch left after that.
    pub async fn empty_bin(
        &self,
        batch: &BinBatch,
        context: MutationContext,
    ) -> Result<BinEmptied, ObjectError> {
        self.deletes_for_good()?;
        let cutoff = batch.cutoff.trunc_subsecs(6);
        // Nothing was deleted before 1970, and not every store can compare
        // with a moment long before it.
        if cutoff < DateTime::UNIX_EPOCH {
            return Err(ObjectError::invalid(
                "cutoff",
                "recycle_bin.cutoff_invalid",
                "send the one that came with the question",
            ));
        }
        let (after, expected) = match (&batch.cursor, &batch.fingerprint) {
            (Some(cursor), _) => {
                let (after, expected) = parse_cursor(cursor, cutoff)?;
                (Some(after), expected)
            }
            (None, Some(fingerprint)) => (None, fingerprint.clone()),
            (None, None) => {
                return Err(ObjectError::invalid(
                    "fingerprint",
                    "recycle_bin.fingerprint_required",
                    "send the one that came with the question",
                ));
            }
        };
        let mut attempt = 1;
        loop {
            let done = self
                .empty_batch(cutoff, batch.count, &expected, after, &context)
                .await;
            match done {
                Err(error) if attempt < ATTEMPTS && gave_way(&error) => attempt += 1,
                result => return result,
            }
        }
    }

    async fn empty_batch(
        &self,
        cutoff: DateTime<Utc>,
        count: i64,
        expected: &str,
        mut after: Option<Position>,
        context: &MutationContext,
    ) -> Result<BinEmptied, ObjectError> {
        let tenant = self.caller().tenant_id();
        if cutoff > self.stamp_time() {
            return Err(ObjectError::Conflict(BIN_CHANGED));
        }
        let mut run = PurgeRun::new();
        self.prepare_purge(&mut run).await?;
        let mut held = run.into_held();
        let mut tx = self.begin().await?;
        let mut counted = going(&tx.bin_contents(cutoff).await?);
        if i64::try_from(counted.len()).ok() != Some(count)
            || fingerprint(tenant, cutoff, &counted) != expected
        {
            return Err(ObjectError::Conflict(BIN_CHANGED));
        }
        let mut done = BinEmptied::default();
        let mut claimed = ClaimedRecords::default();
        let mut more = true;
        'windows: for _ in 0..WINDOWS {
            let window = tx.purge_candidates(cutoff, after, WINDOW).await?;
            more = window.len() == WINDOW as usize;
            let ids: Vec<Uuid> = window.iter().map(|(id, _)| *id).collect();
            Self::held_now(tx.as_mut(), &ids, &mut held).await?;
            let mut masters: BTreeMap<Uuid, Vec<Position>> = BTreeMap::new();
            for tie in tx.bin_details(&ids).await? {
                masters
                    .entry(tie.detail)
                    .or_default()
                    .push((tie.master_deleted_at, tie.master));
            }
            for (id, deleted_at) in window {
                if claimed.len() >= PURGE_BATCH as usize {
                    more = true;
                    break 'windows;
                }
                let here = (deleted_at, id);
                after = Some(here);
                if held.contains(&id) {
                    done.feature_off += 1;
                    continue;
                }
                // A detail goes when its master does, further on, so that a
                // page closed between two batches leaves no master that can
                // still be restored without it.
                let waits = masters
                    .get(&id)
                    .into_iter()
                    .flatten()
                    .any(|master| *master > here && master.0 < cutoff);
                if waits || claimed.holds(id) {
                    continue;
                }
                if let Some(taken) = claimed
                    .claim(tx.as_mut(), id, Some(cutoff), Some(cutoff))
                    .await?
                {
                    if !taken.barred {
                        claimed.add(taken);
                    }
                }
            }
            if !more {
                break;
            }
        }
        // Something came to the bin since it was counted, as the detail of a
        // record that was.
        for record in claimed.records() {
            if counted.remove(&record.id) != Some(record.version) {
                return Err(ObjectError::Conflict(BIN_CHANGED));
            }
        }
        if !claimed.is_empty() {
            let removal = self.removal(context, json!({"emptied": true, "deleted_before": cutoff}));
            let removed = self
                .remove_claimed(tx.as_mut(), &mut claimed, *context, removal)
                .await?;
            done.deleted = removed.records;
            for (id, before, after) in removed.edited {
                if let Some(version) = counted.get_mut(&id).filter(|version| **version == before) {
                    *version = after;
                }
            }
        }
        // The next batch goes by what is left, which may be less than was
        // counted, after a restore, and nothing else.
        let left = going(&tx.bin_contents(cutoff).await?);
        if left
            .iter()
            .any(|(id, version)| counted.get(id) != Some(version))
        {
            return Err(ObjectError::Conflict(BIN_CHANGED));
        }
        tx.commit().await?;
        done.remaining = i64::try_from(left.len()).unwrap_or(i64::MAX);
        done.next_cursor = after
            .filter(|_| more)
            .map(|position| cursor(position, fingerprint(tenant, cutoff, &left)));
        Ok(done)
    }
}

/// `record` if it is in the bin as the member saw it.
fn as_shown(record: Record, choice: &BinChoice, earlier: &Earlier) -> Found {
    if record.deleted_at.is_none() {
        Err(BinStays::Restored)
    } else if record.version != earlier.version(record.id, choice.version) {
        Err(BinStays::VersionConflict)
    } else {
        Ok(record)
    }
}
