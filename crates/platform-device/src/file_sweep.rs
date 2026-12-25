//! The open local workspace's file sweep (ADR 0055 §4): as it opens, when
//! the phone is unlocked, and about once a day while it stays open.

use crate::backup::BackupKeyStore;
use crate::file_saves::FileSaves;
use chrono::{DateTime, TimeDelta, Utc};
use platform_objects::record_files::{Markers, RecordFiles};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use tokio::sync::Notify;
use tokio::task::JoinHandle;
use uuid::Uuid;

/// How often the time since the last sweep is looked at. The clock is
/// asked rather than one long sleep trusted, which stands still while the
/// phone sleeps.
const LOOK_EVERY: Duration = Duration::from_secs(3_600);

/// The sweep of the workspace that is open, if one is.
#[derive(Default)]
pub(crate) struct FileSweep {
    task: Mutex<Option<JoinHandle<()>>>,
    asked: Arc<Notify>,
}

impl FileSweep {
    pub(crate) fn start(
        &self,
        workspace: Uuid,
        files: RecordFiles,
        backup_keys: Arc<dyn BackupKeyStore>,
        saves: Arc<FileSaves>,
    ) {
        let asked = self.asked.clone();
        let task = tokio::spawn(async move {
            let mut last = None;
            loop {
                // What waits to be saved, before looking for what nobody holds.
                saves.retry();
                if due(last, Utc::now()) && sweep(workspace, &files, backup_keys.as_ref()).await {
                    last = Some(Utc::now());
                }
                if tokio::time::timeout(LOOK_EVERY, asked.notified())
                    .await
                    .is_ok()
                {
                    // Due now, and still due if this one fails.
                    last = None;
                }
            }
        });
        if let Some(earlier) = self.replace(Some(task)) {
            earlier.abort();
        }
    }

    /// Sweeps the open workspace now, or once more after the sweep under way.
    pub(crate) fn ask(&self) {
        self.asked.notify_one();
    }

    /// Stops the sweep, and answers once it has let go of the files.
    pub(crate) async fn stop(&self) {
        if let Some(task) = self.replace(None) {
            task.abort();
            let _ = task.await;
        }
    }

    fn replace(&self, task: Option<JoinHandle<()>>) -> Option<JoinHandle<()>> {
        std::mem::replace(
            &mut *self.task.lock().unwrap_or_else(PoisonError::into_inner),
            task,
        )
    }
}

/// A day after the last sweep that worked, or when the clock went back.
fn due(last: Option<DateTime<Utc>>, now: DateTime<Utc>) -> bool {
    last.is_none_or(|last| now < last || now - last >= TimeDelta::days(1))
}

/// Whether it worked. If not, as when the phone locked, it is tried again
/// at the next look.
async fn sweep(workspace: Uuid, files: &RecordFiles, backup_keys: &dyn BackupKeyStore) -> bool {
    // Only a certain answer that no backup was ever made lets markers go.
    let markers = match backup_keys.get(workspace).await {
        Ok(None) => Markers::Forget,
        Ok(Some(_)) | Err(_) => Markers::Keep,
    };
    match files.sweep(markers).await {
        Ok(_) => true,
        Err(error) => {
            tracing::warn!(%error, "files not swept");
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sweep_is_due_at_opening_and_a_day_after_the_last() {
        let now = Utc::now();
        assert!(due(None, now));
        assert!(!due(Some(now), now));
        assert!(!due(Some(now), now + TimeDelta::hours(23)));
        assert!(due(Some(now), now + TimeDelta::hours(24)));
        assert!(due(Some(now), now - TimeDelta::hours(1)));
    }

    /// Backup keys that can be out of reach.
    struct Keys(Option<crate::backup::MemoryBackupKeys>);

    #[async_trait::async_trait]
    impl BackupKeyStore for Keys {
        async fn get(
            &self,
            workspace: Uuid,
        ) -> Result<Option<crate::backup::StoredBackupKey>, crate::KeyError> {
            match &self.0 {
                Some(keys) => keys.get(workspace).await,
                None => Err(crate::KeyError::Unavailable),
            }
        }

        async fn put(
            &self,
            _: Uuid,
            _: &crate::backup::StoredBackupKey,
        ) -> Result<(), crate::KeyError> {
            Err(crate::KeyError::Unavailable)
        }

        async fn find(&self, _: &str) -> Result<Option<crate::DatabaseKey>, crate::KeyError> {
            Err(crate::KeyError::Unavailable)
        }

        async fn forget(&self, _: Uuid) -> Result<(), crate::KeyError> {
            Err(crate::KeyError::Unavailable)
        }
    }

    /// Only a certain answer that there was never a backup lets go of the
    /// markers of erased files.
    #[tokio::test]
    async fn markers_go_only_when_there_was_certainly_no_backup() {
        use crate::backup::{MemoryBackupKeys, RecoveryKey, StoredBackupKey};
        use platform_objects::store::{SqliteObjectStore, SQLITE_MIGRATIONS};
        use platform_storage::sqlite::SqliteTenantDatabases;

        let workspace = Uuid::now_v7();
        let backed_up = MemoryBackupKeys::default();
        let recovery = RecoveryKey::generate().expect("recovery key");
        let key = StoredBackupKey::new(recovery.backup_key().expect("key")).expect("set");
        backed_up.put(workspace, &key).await.expect("kept");
        for (keys, left) in [
            (Keys(Some(backed_up)), 1_i64),
            (Keys(None), 1),
            (Keys(Some(MemoryBackupKeys::default())), 0),
        ] {
            let directory = tempfile::tempdir().expect("dir");
            let databases = Arc::new(SqliteTenantDatabases::new(
                directory.path(),
                SQLITE_MIGRATIONS,
            ));
            let pool = databases.create(workspace).await.expect("workspace");
            sqlx::query(
                "INSERT INTO record_files (tenant_id, id, record_id, field_id, bytes, added_at) \
                 VALUES (?1, 'erased', 'gone', 'field', 1, '')",
            )
            .bind(workspace.to_string())
            .execute(&pool)
            .await
            .expect("marker");
            let files = RecordFiles::new(
                Arc::new(SqliteObjectStore::new(databases.clone())),
                Arc::new(databases.files().clone()),
                workspace,
            );
            assert!(sweep(workspace, &files, &keys).await);
            let markers: i64 = sqlx::query_scalar("SELECT count(*) FROM record_files")
                .fetch_one(&pool)
                .await
                .expect("count");
            assert_eq!(markers, left);
            databases.close_all().await;
        }
    }
}
