//! The open local workspace's file sweep (ADR 0055 §4): as it opens, and
//! about once a day while it stays open.

use crate::backup::BackupKeyStore;
use chrono::{DateTime, TimeDelta, Utc};
use platform_objects::record_files::{Markers, RecordFiles};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use tokio::task::JoinHandle;
use uuid::Uuid;

/// How often the time since the last sweep is looked at. The clock is
/// asked rather than one long sleep trusted, which stands still while the
/// phone sleeps.
const LOOK_EVERY: Duration = Duration::from_secs(3_600);

/// The sweep of the workspace that is open, if one is.
#[derive(Default)]
pub(crate) struct FileSweep(Mutex<Option<JoinHandle<()>>>);

impl FileSweep {
    pub(crate) fn start(
        &self,
        workspace: Uuid,
        files: RecordFiles,
        backup_keys: Arc<dyn BackupKeyStore>,
    ) {
        let task = tokio::spawn(async move {
            let mut last = None;
            loop {
                if due(last, Utc::now()) && sweep(workspace, &files, backup_keys.as_ref()).await {
                    last = Some(Utc::now());
                }
                tokio::time::sleep(LOOK_EVERY).await;
            }
        });
        if let Some(earlier) = self.replace(Some(task)) {
            earlier.abort();
        }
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
            &mut *self.0.lock().unwrap_or_else(PoisonError::into_inner),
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
}
