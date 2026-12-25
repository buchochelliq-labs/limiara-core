//! Where looked-up positions are kept: one table of the workspace's own
//! encrypted file, so signing out, a wipe and deleting the workspace take it
//! with the file and its key.
//!
//! The table is the device's, not the object engine's: no route, query,
//! export, sync or search of the engine knows it, and it is emptied in every
//! copy made of the file and in every file restored from one.

use super::Kept;
use chrono::{DateTime, Duration, Utc};
use platform_objects::record_places::AddressPath;
use platform_storage::sqlite::{
    parse_timestamp, timestamp, SqliteStoreError, SqliteTenantDatabases, TenantMigration,
};
use uuid::Uuid;

/// The tables of the device's own that a workspace's file holds. The owner
/// keeps them apart from the engine's steps, whatever number those reach.
const DEVICE_MIGRATIONS: &[TenantMigration] = &[TenantMigration {
    owner: "platform.device",
    id: "0001_positions",
    sql: r#"
CREATE TABLE device_positions (
    tenant_id TEXT NOT NULL,
    object TEXT NOT NULL,
    record TEXT NOT NULL,
    path TEXT NOT NULL,
    digest TEXT NOT NULL,
    latitude REAL,
    longitude REAL,
    precise INTEGER NOT NULL,
    looked_up_at TEXT NOT NULL,
    PRIMARY KEY (tenant_id, object, record, path)
);
CREATE INDEX device_positions_digest ON device_positions (tenant_id, digest)
"#,
}];

/// What a device's workspace file holds: the engine's tables, then the
/// device's.
pub fn file_migrations() -> Vec<TenantMigration> {
    [
        platform_objects::store::sqlite::SQLITE_MIGRATIONS,
        DEVICE_MIGRATIONS,
    ]
    .concat()
}

/// The tables emptied in every copy of a workspace's file: the engine's
/// and the device's.
pub const COPY_CLEARED_TABLES: &[&str] = &[
    "replica_drafts",
    "replica_draft_notices",
    "device_positions",
];
/// The tables emptied in every file restored from a copy.
pub const RESTORE_CLEARED_TABLES: &[&str] = &["recycle_bin_removal", "device_positions"];

/// Whose address a position is of.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct Key {
    pub object: String,
    pub record: String,
    pub path: AddressPath,
}

/// One row: the address it was looked up for, by digest, and the answer.
pub(super) struct Row {
    pub key: Key,
    pub digest: String,
}

fn fault(error: sqlx::Error) -> SqliteStoreError {
    error.into()
}

/// A row's place, `None` for an address nothing was found for.
type Answer = (Option<f64>, Option<f64>, bool, String);
/// The digest it was looked up for, then as [`Answer`].
type DigestAndAnswer = (String, Option<f64>, Option<f64>, bool, String);

fn kept((latitude, longitude, precise, at): Answer) -> Option<(Kept, DateTime<Utc>)> {
    let at = parse_timestamp(&at)?;
    let kept = match (latitude, longitude) {
        (Some(latitude), Some(longitude)) => Kept::At {
            latitude,
            longitude,
            precise,
        },
        _ => Kept::Nothing,
    };
    Some((kept, at))
}

/// One workspace's table.
#[derive(Clone)]
pub(super) struct Table {
    files: std::sync::Arc<SqliteTenantDatabases>,
    workspace: Uuid,
}

impl Table {
    pub fn new(workspace: Uuid, files: std::sync::Arc<SqliteTenantDatabases>) -> Self {
        Self { files, workspace }
    }

    pub fn workspace(&self) -> Uuid {
        self.workspace
    }

    /// What is kept for the address `digest` at `key`, unless it is out of
    /// date at `now`: the record's own answer, or the one kept for the same
    /// address of another record, then with the time it was looked up, for
    /// the caller to keep for this one too. Nothing is written here, since a
    /// write may wait seconds for another's, such as a sync's.
    pub async fn find(
        &self,
        key: &Key,
        digest: &str,
        now: DateTime<Utc>,
    ) -> Result<Option<(Kept, Option<DateTime<Utc>>)>, SqliteStoreError> {
        let tenant = self.workspace.to_string();
        let path = key.path.key();
        let fresh = |(kept, at): &(Kept, DateTime<Utc>)| super::is_fresh(kept, *at, now);
        let pool = self.files.pool(self.workspace).await?;
        let own: Option<DigestAndAnswer> = sqlx::query_as(
            "SELECT digest, latitude, longitude, precise, looked_up_at FROM device_positions \
             WHERE tenant_id = ?1 AND object = ?2 AND record = ?3 AND path = ?4",
        )
        .bind(&tenant)
        .bind(&key.object)
        .bind(&key.record)
        .bind(&path)
        .fetch_optional(&pool)
        .await
        .map_err(fault)?;
        if let Some((found, latitude, longitude, precise, at)) = own {
            if found == digest {
                let own = kept((latitude, longitude, precise, at)).filter(fresh);
                return Ok(own.map(|(kept, _)| (kept, None)));
            }
        }
        let same: Option<Answer> = sqlx::query_as(
            "SELECT latitude, longitude, precise, looked_up_at FROM device_positions \
             WHERE tenant_id = ?1 AND digest = ?2 ORDER BY looked_up_at DESC LIMIT 1",
        )
        .bind(&tenant)
        .bind(digest)
        .fetch_optional(&pool)
        .await
        .map_err(fault)?;
        let same = same.and_then(kept).filter(fresh);
        Ok(same.map(|(kept, at)| (kept, Some(at))))
    }

    pub async fn keep(
        &self,
        key: &Key,
        digest: &str,
        answer: &Kept,
        at: DateTime<Utc>,
    ) -> Result<(), SqliteStoreError> {
        let (latitude, longitude, precise) = match answer {
            Kept::At {
                latitude,
                longitude,
                precise,
            } => (Some(*latitude), Some(*longitude), *precise),
            Kept::Nothing => (None, None, false),
        };
        let mut tx = self.files.begin(self.workspace).await?;
        sqlx::query(
            "INSERT INTO device_positions \
             (tenant_id, object, record, path, digest, latitude, longitude, precise, looked_up_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9) \
             ON CONFLICT (tenant_id, object, record, path) DO UPDATE SET \
             digest = excluded.digest, latitude = excluded.latitude, \
             longitude = excluded.longitude, precise = excluded.precise, \
             looked_up_at = excluded.looked_up_at",
        )
        .bind(self.workspace.to_string())
        .bind(&key.object)
        .bind(&key.record)
        .bind(key.path.key())
        .bind(digest)
        .bind(latitude)
        .bind(longitude)
        .bind(precise)
        .bind(timestamp(at))
        .execute(&mut *tx)
        .await
        .map_err(fault)?;
        tx.commit().await.map_err(fault)
    }

    pub async fn remove(&self, key: &Key) -> Result<(), SqliteStoreError> {
        let mut tx = self.files.begin(self.workspace).await?;
        sqlx::query(
            "DELETE FROM device_positions \
             WHERE tenant_id = ?1 AND object = ?2 AND record = ?3 AND path = ?4",
        )
        .bind(self.workspace.to_string())
        .bind(&key.object)
        .bind(&key.record)
        .bind(key.path.key())
        .execute(&mut *tx)
        .await
        .map_err(fault)?;
        tx.commit().await.map_err(fault)
    }

    /// Deletes what is out of date at `now`, by the time it was looked up
    /// alone, so it needs nothing of the engine. A time ahead of the clock
    /// counts as out of date: the clock was changed, and how old the answer
    /// is cannot be known.
    pub async fn expire(&self, now: DateTime<Utc>) -> Result<(), SqliteStoreError> {
        let mut tx = self.files.begin(self.workspace).await?;
        sqlx::query(
            "DELETE FROM device_positions WHERE tenant_id = ?1 AND (looked_up_at <= ?2 \
             OR looked_up_at > ?3 OR (latitude IS NULL AND looked_up_at <= ?4))",
        )
        .bind(self.workspace.to_string())
        .bind(timestamp(now - Duration::days(super::KEEP_DAYS)))
        .bind(timestamp(now))
        .bind(timestamp(now - Duration::hours(super::KEEP_NOTHING_HOURS)))
        .execute(&mut *tx)
        .await
        .map_err(fault)?;
        tx.commit().await.map_err(fault)
    }

    pub async fn clear(&self) -> Result<(), SqliteStoreError> {
        let mut tx = self.files.begin(self.workspace).await?;
        sqlx::query("DELETE FROM device_positions WHERE tenant_id = ?1")
            .bind(self.workspace.to_string())
            .execute(&mut *tx)
            .await
            .map_err(fault)?;
        tx.commit().await.map_err(fault)
    }

    pub async fn rows(&self) -> Result<Vec<Row>, SqliteStoreError> {
        let pool = self.files.pool(self.workspace).await?;
        let rows: Vec<(String, String, String, String)> = sqlx::query_as(
            "SELECT object, record, path, digest FROM device_positions WHERE tenant_id = ?1",
        )
        .bind(self.workspace.to_string())
        .fetch_all(&pool)
        .await
        .map_err(fault)?;
        Ok(rows
            .into_iter()
            .map(|(object, record, path, digest)| Row {
                key: Key {
                    object,
                    record,
                    path: AddressPath::from_key(&path),
                },
                digest,
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_engine_clears_in_a_copy_is_cleared_too() {
        use platform_objects::store::sqlite as engine;
        for (ours, theirs) in [
            (COPY_CLEARED_TABLES, engine::COPY_CLEARED_TABLES),
            (RESTORE_CLEARED_TABLES, engine::RESTORE_CLEARED_TABLES),
        ] {
            assert!(theirs.iter().all(|table| ours.contains(table)));
            assert!(ours.contains(&"device_positions"));
        }
    }

    /// Someone else, such as a sync, may write for seconds: what is known is
    /// answered meanwhile, also for another record at the same address.
    #[tokio::test]
    async fn what_is_known_is_answered_while_another_writes() {
        let directory = tempfile::tempdir().expect("directory");
        let files = SqliteTenantDatabases::new(directory.path(), &file_migrations());
        let files = std::sync::Arc::new(files);
        let workspace = Uuid::now_v7();
        let table = Table::new(workspace, files.clone());
        let key = |record: &str| Key {
            object: "acme.rounds:stop".into(),
            record: record.into(),
            path: AddressPath::own("site"),
        };
        let at = Utc::now();
        let place = Kept::At {
            latitude: 1.0,
            longitude: 2.0,
            precise: true,
        };
        table
            .keep(&key("one"), "here", &place, at)
            .await
            .expect("kept");

        let write = files.begin(workspace).await.expect("write");
        let started = std::time::Instant::now();
        let own = table.find(&key("one"), "here", at).await.expect("read");
        assert_eq!(own, Some((place, None)));
        let (found, looked_up) = table
            .find(&key("two"), "here", at)
            .await
            .expect("read")
            .expect("known");
        assert_eq!(found, place);
        assert!(looked_up.is_some());
        // An address that changed has no answer yet.
        let moved = table.find(&key("one"), "there", at).await.expect("read");
        assert_eq!(moved, None);
        assert!(started.elapsed() < std::time::Duration::from_secs(1));
        drop(write);
        assert_eq!(table.rows().await.expect("read").len(), 1);
        files.close_all().await;
    }
}
