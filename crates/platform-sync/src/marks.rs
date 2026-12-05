//! Marks around each sync step, so the device can tell its battery reports
//! which work cost what (iOS MetricKit signposts, ADR 0024).
//!
//! A step is marked only while it holds the client's step lock, so waiting
//! for another step is not counted. The marks carry the step's name and
//! nothing else: no workspace, record or server.

use std::sync::Arc;

/// A step of syncing, as the battery reports name it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SyncStep {
    /// A full sync: definitions when they moved, revocations after a
    /// reconnect, the member's queued changes, then the server's.
    CatchUp,
    /// A background sync within a budget, after a push notification.
    Wake,
    /// Confirming contact with the server while the stream stays open.
    Renew,
    /// Sending the member's queued changes.
    Push,
    /// Fetching changed definitions the stream announced.
    Definitions,
    /// Applying one change the stream announced.
    PullChange,
}

impl SyncStep {
    pub const ALL: [SyncStep; 6] = [
        SyncStep::CatchUp,
        SyncStep::Wake,
        SyncStep::Renew,
        SyncStep::Push,
        SyncStep::Definitions,
        SyncStep::PullChange,
    ];

    /// The step's stable name.
    pub fn name(self) -> &'static str {
        match self {
            SyncStep::CatchUp => "sync_catch_up",
            SyncStep::Wake => "sync_wake",
            SyncStep::Renew => "sync_renew",
            SyncStep::Push => "sync_push",
            SyncStep::Definitions => "sync_definitions",
            SyncStep::PullChange => "sync_pull_change",
        }
    }
}

/// Receives the marks. `begin` answers an id that `end` gets back, so
/// steps of the same kind that overlap can be told apart. Both must be
/// quick and must not block: they run inside the step.
pub trait StepMarks: Send + Sync {
    fn begin(&self, step: SyncStep) -> u64;
    fn end(&self, step: SyncStep, mark: u64);
}

/// Ends its step's mark when dropped, however the step ends.
pub(crate) struct Marked {
    marks: Option<(Arc<dyn StepMarks>, SyncStep, u64)>,
}

impl Marked {
    pub(crate) fn begin(marks: Option<&Arc<dyn StepMarks>>, step: SyncStep) -> Self {
        Self {
            marks: marks.map(|marks| {
                let id = marks.begin(step);
                (marks.clone(), step, id)
            }),
        }
    }
}

impl Drop for Marked {
    fn drop(&mut self) {
        if let Some((marks, step, id)) = self.marks.take() {
            marks.end(step, id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[derive(Default)]
    struct Recorded(Mutex<Vec<(&'static str, &'static str, u64)>>);

    impl StepMarks for Recorded {
        fn begin(&self, step: SyncStep) -> u64 {
            let mut marks = self.0.lock().expect("marks");
            let id = marks.len() as u64 + 1;
            marks.push(("begin", step.name(), id));
            id
        }

        fn end(&self, step: SyncStep, mark: u64) {
            self.0
                .lock()
                .expect("marks")
                .push(("end", step.name(), mark));
        }
    }

    #[test]
    fn a_mark_ends_when_its_step_does_even_on_an_early_return() {
        let recorded = Arc::new(Recorded::default());
        let marks: Arc<dyn StepMarks> = recorded.clone();
        fn step(marks: &Arc<dyn StepMarks>, fail: bool) -> Result<(), ()> {
            let _marked = Marked::begin(Some(marks), SyncStep::Push);
            if fail {
                return Err(());
            }
            Ok(())
        }
        assert!(step(&marks, true).is_err());
        assert!(step(&marks, false).is_ok());
        assert_eq!(
            *recorded.0.lock().expect("marks"),
            vec![
                ("begin", "sync_push", 1),
                ("end", "sync_push", 1),
                ("begin", "sync_push", 3),
                ("end", "sync_push", 3),
            ]
        );
    }

    #[test]
    fn without_marks_nothing_is_called() {
        let _marked = Marked::begin(None, SyncStep::CatchUp);
    }

    #[test]
    fn step_names_are_distinct() {
        let names: std::collections::HashSet<_> =
            SyncStep::ALL.iter().map(|step| step.name()).collect();
        assert_eq!(names.len(), SyncStep::ALL.len());
    }
}
