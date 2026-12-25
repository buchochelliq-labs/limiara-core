//! When a workspace kept only on a device starts removing what is in its
//! recycle bins for good (ADR 0055 §5).
//!
//! A server's workspaces are purged by its worker ([`crate::recycle_bin`]).
//! A workspace that lives on one device has no worker, and for a long time
//! nothing left its bins, so nothing may go before the member has been
//! told. One date per workspace decides:
//!
//! - **While there is no date, nothing is purged.** It is set only when the
//!   page reports that it showed the member the notice, naming every bin
//!   that holds something and every object with files waiting to be erased,
//!   or was in front with nothing to name ([`ObjectService::removal_told`]).
//! - **It is [`REMOVAL_NOTICE`] ahead,** the 15 days of the bin and 7 more:
//!   the largest jump of the clock that goes unnoticed ([`CLOCK_JUMP`]).
//! - **A jump of the clock sets it again** from the clock's new time: more
//!   than an hour back ([`CLOCK_CORRECTION`]) or 7 days on. The
//!   latest time the workspace has seen is kept beside it and compared when
//!   the app opens the workspace, each hour while it is open, before each
//!   purge transaction and in the transaction of each delete, of a record,
//!   a field or an object, since a delete takes its time from the clock.
//! - **Files wait for it too:** those a record stopped holding, and those of
//!   a deleted field or object, are erased by the same purge once they have
//!   waited the bin's 15 days.
//! - **Turning a plugin on clears it:** its bins open again, and the member
//!   has not been told about them.
//! - **A restored backup has none:** the storage layer empties the table
//!   ([`crate::store::sqlite::RESTORE_CLEARED_TABLES`]).
//!
//! Only an engine made with [`ObjectService::with_own_recycle_bin`] keeps
//! the date and purges by it. A server's engine and a synced replica's
//! never do: the server purges, and the replica learns of it.

use crate::recycle_bin::{PurgeRun, RECYCLE_BIN_RETENTION};
use crate::service::ObjectService;
use crate::{ObjectError, ObjectTx};
use chrono::{DateTime, SubsecRound, TimeDelta, Utc};
use serde::Serialize;
use std::sync::Arc;

/// How far ahead the date is set: the bin's 15 days and [`CLOCK_JUMP`].
pub const REMOVAL_NOTICE: TimeDelta = TimeDelta::days(22);
/// The clock moved on by more than this since the workspace last looked is
/// taken as a jump.
pub const CLOCK_JUMP: TimeDelta = TimeDelta::days(7);
/// How far the clock may fall behind the latest time seen before it is taken
/// as a jump: phones correct theirs by a second or so now and then. The
/// latest time seen stays where it was meanwhile, so steps back do not add
/// up unnoticed, and none takes more than this off a record's 15 days.
pub const CLOCK_CORRECTION: TimeDelta = TimeDelta::hours(1);

/// The device's wall clock, which its owner can set.
pub trait WallClock: Send + Sync {
    fn now(&self) -> DateTime<Utc>;
}

/// The system's clock.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemWallClock;

impl WallClock for SystemWallClock {
    fn now(&self) -> DateTime<Utc> {
        Utc::now()
    }
}

/// What the workspace keeps about the date.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RemovalState {
    /// The latest time the workspace has seen on the device's clock.
    pub seen_at: DateTime<Utc>,
    /// Nothing is purged before it, and nothing at all while there is none.
    pub removes_from: Option<DateTime<Utc>>,
    /// The notice was shown and not dismissed yet.
    pub notice_open: bool,
}

impl RemovalState {
    /// The date set now: from the latest time seen, so that a clock up to
    /// [`CLOCK_CORRECTION`] behind it does not shorten the notice.
    fn next_date(&self) -> DateTime<Utc> {
        self.seen_at + REMOVAL_NOTICE
    }

    /// The state once the clock has been read as `now`.
    fn seen(kept: Option<Self>, now: DateTime<Utc>) -> Self {
        let now = now.trunc_subsecs(6);
        let Some(kept) = kept else {
            return Self {
                seen_at: now,
                removes_from: None,
                notice_open: false,
            };
        };
        let jumped = kept.seen_at - now > CLOCK_CORRECTION || now - kept.seen_at > CLOCK_JUMP;
        Self {
            seen_at: if jumped { now } else { now.max(kept.seen_at) },
            removes_from: match kept.removes_from {
                Some(_) if jumped => Some(now + REMOVAL_NOTICE),
                kept => kept,
            },
            notice_open: kept.notice_open,
        }
    }
}

/// One recycle bin that holds records the purge will remove.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RemovalBin {
    /// The object's API name.
    pub object: String,
    pub plural_label: String,
    pub records: i64,
    /// Whether the bin opens and its records can be restored; not once the
    /// object itself was deleted, which cannot be undone.
    pub restorable: bool,
}

/// The files of one object's records that wait to be erased: those a record
/// stopped holding, and those of a deleted field or of the object itself once
/// it was deleted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RemovalFiles {
    /// The object's API name.
    pub object: String,
    pub plural_label: String,
    pub files: i64,
}

/// What the page needs to tell the member.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RemovalStatus {
    /// Whether the date is set. While it is not, nothing is removed.
    pub set: bool,
    /// The date, or what it would be if it were set now.
    pub removes_from: DateTime<Utc>,
    /// Whether to show the notice.
    pub notice: bool,
    /// The bins the notice names: those holding records that go once the
    /// date comes.
    pub bins: Vec<RemovalBin>,
    /// The files it names, by object: those erased once the date comes even
    /// if their record is restored or was never deleted. A record in `bins`
    /// can have some; the ones it still holds go with it and are not here.
    pub files: Vec<RemovalFiles>,
}

/// Removed files erased per transaction.
pub const REMOVED_FILES_BATCH: u32 = 100;

/// What one purge transaction did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OwnPurge {
    /// There is no date, or it has not come: nothing was looked for.
    Held,
    Ran {
        purged: u64,
        /// Files erased, those of the records that went included.
        files: u64,
        /// Whether more may be due.
        more: bool,
    },
}

impl ObjectService {
    /// The engine of a workspace kept only on this device, which purges its
    /// own recycle bins under the removal date and reads `clock` for it and
    /// for the times it stamps on records. Never set on a server's engine,
    /// and without effect on a replica's.
    pub fn with_own_recycle_bin(mut self, clock: Arc<dyn WallClock>) -> Self {
        self.own_bin = Some(clock);
        self
    }

    pub(crate) fn own_bin(&self) -> Option<&Arc<dyn WallClock>> {
        self.own_bin.as_ref().filter(|_| !self.is_replica())
    }

    /// The time a change is stamped with.
    pub(crate) fn stamp_time(&self) -> DateTime<Utc> {
        self.own_bin().map_or_else(Utc::now, |clock| clock.now())
    }

    /// Compares `at`, a time just read from the clock, with the latest the
    /// workspace has seen, and keeps it.
    pub(crate) async fn note_removal_clock(
        &self,
        tx: &mut dyn ObjectTx,
        at: DateTime<Utc>,
    ) -> Result<Option<RemovalState>, ObjectError> {
        if self.own_bin().is_none() {
            return Ok(None);
        }
        let state = RemovalState::seen(tx.removal_state().await?, at);
        tx.put_removal_state(&state).await?;
        Ok(Some(state))
    }

    /// Reads the clock and the date in `tx`, which holds the file's write
    /// lock, so no other transaction can have seen a later time.
    async fn read_removal(
        &self,
        tx: &mut dyn ObjectTx,
    ) -> Result<(RemovalState, DateTime<Utc>), ObjectError> {
        let Some(now) = self.own_bin().map(|clock| clock.now().trunc_subsecs(6)) else {
            return Err(ObjectError::PermissionDenied);
        };
        let state = self
            .note_removal_clock(tx, now)
            .await?
            .ok_or(ObjectError::Invariant)?;
        Ok((state, now))
    }

    /// What the notice says for `state`, read without the write lock: the
    /// member's saves do not wait for it.
    async fn removal_status_of(&self, state: RemovalState) -> Result<RemovalStatus, ObjectError> {
        let mut tx = self.begin_read().await?;
        // Once the date is set, only what will have been 15 days in the bin
        // by then goes on it.
        let before = state.removes_from.map(|date| date - RECYCLE_BIN_RETENTION);
        let mut bins = tx.removal_bins(before).await?;
        let mut files = tx.waiting_files(before).await?;
        if let Some(labels) = tx.label_book().await? {
            for bin in &mut bins {
                labels.plural(&bin.object, &mut bin.plural_label);
            }
            for kept in &mut files {
                labels.plural(&kept.object, &mut kept.plural_label);
            }
            // In the order of the names shown.
            bins.sort_by(|a, b| (&a.plural_label, &a.object).cmp(&(&b.plural_label, &b.object)));
            files.sort_by(|a, b| (&a.plural_label, &a.object).cmp(&(&b.plural_label, &b.object)));
        }
        let some = !bins.is_empty() || !files.is_empty();
        Ok(RemovalStatus {
            set: state.removes_from.is_some(),
            removes_from: state.removes_from.unwrap_or_else(|| state.next_date()),
            notice: some && (state.removes_from.is_none() || state.notice_open),
            bins,
            files,
        })
    }

    /// The removal date, and what the notice says about it.
    pub async fn removal_status(&self) -> Result<RemovalStatus, ObjectError> {
        let mut tx = self.begin().await?;
        let (state, _) = self.read_removal(tx.as_mut()).await?;
        tx.commit().await?;
        self.removal_status_of(state).await
    }

    /// The page showed the member, in front, a notice naming `bins` and the
    /// objects whose `files` wait to be erased (object API names), or was in
    /// front with none to name. Without a date, that sets it, unless a bin
    /// holding something, or files, were not named: the answer then names
    /// them, for the page to show. `dismissed` when the member closed the
    /// notice.
    pub async fn removal_told(
        &self,
        bins: &[String],
        files: &[String],
        dismissed: bool,
    ) -> Result<RemovalStatus, ObjectError> {
        let mut tx = self.begin().await?;
        let (mut state, _) = self.read_removal(tx.as_mut()).await?;
        if state.removes_from.is_none() {
            // Under the write lock, so that a plugin turned on meanwhile
            // opens no bin the member was not told about.
            let holding = tx.removal_bins(None).await?;
            let waiting = tx.waiting_files(None).await?;
            if holding.iter().all(|bin| bins.contains(&bin.object))
                && waiting.iter().all(|kept| files.contains(&kept.object))
            {
                state.removes_from = Some(state.next_date());
                state.notice_open = !holding.is_empty() || !waiting.is_empty();
            }
        }
        if dismissed && state.removes_from.is_some() {
            state.notice_open = false;
        }
        tx.put_removal_state(&state).await?;
        tx.commit().await?;
        self.removal_status_of(state).await
    }

    /// One purge transaction in a workspace kept only on this device. The
    /// clock and the date are read in the same transaction, before anything
    /// is looked for; a failure to read them purges nothing. Removed files
    /// go with the records, up to [`REMOVED_FILES_BATCH`] of them. Refused for
    /// any other workspace, whose server purges it.
    pub async fn purge_own_batch(&self, run: &mut PurgeRun) -> Result<OwnPurge, ObjectError> {
        run.may_have_removed = false;
        let mut tx = self.begin().await?;
        let (mut state, mut now) = self.read_removal(tx.as_mut()).await?;
        let due = |state: RemovalState, now| state.removes_from.is_some_and(|date| now >= date);
        if due(state, now) && !run.is_ready() {
            // Read outside the write lock; the date is then read again.
            tx.commit().await?;
            self.prepare_purge(run).await?;
            tx = self.begin().await?;
            (state, now) = self.read_removal(tx.as_mut()).await?;
        }
        let done = if due(state, now) {
            let cutoff = now - RECYCLE_BIN_RETENTION;
            let (purged, more) = self.purge_batch_in(tx.as_mut(), cutoff, run, now).await?;
            // Those of the records that went are erased already.
            let removed = tx.erase_removed_files(cutoff, REMOVED_FILES_BATCH).await?;
            let files = tx.files_erased();
            // From here an answer that never comes, or an error, does not
            // say whether the commit was made.
            run.may_have_removed = purged > 0 || files > 0;
            OwnPurge::Ran {
                purged,
                files,
                more: more || removed == u64::from(REMOVED_FILES_BATCH),
            }
        } else {
            OwnPurge::Held
        };
        // The time seen is kept whether or not anything was purged.
        tx.commit().await?;
        Ok(done)
    }
}

/// Forgets the date, because bins the member was not told about opened. A
/// workspace that never kept one is left alone.
pub(crate) async fn clear_removal_date(tx: &mut dyn ObjectTx) -> Result<(), ObjectError> {
    if let Some(state) = tx.removal_state().await? {
        tx.put_removal_state(&RemovalState {
            removes_from: None,
            notice_open: false,
            ..state
        })
        .await?;
    }
    Ok(())
}
