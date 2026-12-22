//! Marks around what the device does, so the platform's battery reports
//! can say which work cost what (ADR 0024; on iOS, MetricKit signposts:
//! `docs/operations/battery.md`).
//!
//! An action is one of a fixed set of names. A mark carries the name and
//! nothing else: never a workspace, an object, a record or a search term.
//! Requests through the bridge are classified by their method and the
//! shape of their path alone.

use http::Method;
use platform_sync::{StepMarks, SyncStep};
use std::sync::Arc;

/// What the device was doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Action {
    /// A step of syncing a workspace with its server.
    Sync(SyncStep),
    /// Creating a local workspace: its key, database and tables.
    LocalCreate,
    /// Opening a local workspace.
    LocalOpen,
    /// Deleting a local workspace and its key.
    LocalDelete,
    /// The phone locking: the local workspace's file is closed.
    Lock,
    /// The phone unlocking: the file may open again.
    Unlock,
    /// Creating, changing, deleting or restoring a record.
    RecordSave,
    /// Opening one record.
    RecordRead,
    /// A page of records.
    RecordList,
    /// A record's history.
    History,
    /// A search.
    Search,
    /// A query.
    Query,
    /// Any other read through the bridge: definitions, layouts, the shell.
    OtherRead,
    /// Any other write through the bridge.
    OtherWrite,
    /// Sharing the battery summaries with the workspace's server, or
    /// taking them back, when the member chose to share them.
    EnergyShare,
}

impl Action {
    /// Every action, for checks that each has a name the platform knows.
    pub fn all() -> Vec<Action> {
        let mut all: Vec<Action> = SyncStep::ALL
            .iter()
            .map(|step| Action::Sync(*step))
            .collect();
        all.extend([
            Action::LocalCreate,
            Action::LocalOpen,
            Action::LocalDelete,
            Action::Lock,
            Action::Unlock,
            Action::RecordSave,
            Action::RecordRead,
            Action::RecordList,
            Action::History,
            Action::Search,
            Action::Query,
            Action::OtherRead,
            Action::OtherWrite,
            Action::EnergyShare,
        ]);
        all
    }

    /// The action's stable name, as the battery reports show it.
    pub fn name(self) -> &'static str {
        match self {
            Action::Sync(step) => step.name(),
            Action::LocalCreate => "local_create",
            Action::LocalOpen => "local_open",
            Action::LocalDelete => "local_delete",
            Action::Lock => "lock",
            Action::Unlock => "unlock",
            Action::RecordSave => "record_save",
            Action::RecordRead => "record_read",
            Action::RecordList => "record_list",
            Action::History => "history",
            Action::Search => "search",
            Action::Query => "query",
            Action::OtherRead => "other_read",
            Action::OtherWrite => "other_write",
            Action::EnergyShare => "energy_share",
        }
    }

    /// What a request through the bridge does, from its method and path.
    pub fn of_request(method: &Method, path: &str) -> Action {
        let reads = matches!(*method, Method::GET | Method::HEAD);
        // The path alone: a query string is never looked at.
        let path = path.split(['?', '#']).next().unwrap_or_default();
        let segments: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
        // `/api/v1/workspaces/{workspace}/...`: what follows the workspace.
        let rest = match segments.iter().position(|part| *part == "workspaces") {
            Some(at) if segments.len() > at + 2 => &segments[at + 2..],
            _ => {
                return if reads {
                    Action::OtherRead
                } else {
                    Action::OtherWrite
                }
            }
        };
        match rest {
            ["objects", _, "records"] if reads => Action::RecordList,
            ["objects", _, "records"] => Action::RecordSave,
            ["objects", _, "records", _] if reads => Action::RecordRead,
            ["objects", _, "records", _] => Action::RecordSave,
            ["objects", _, "records", _, "history"] if reads => Action::History,
            ["objects", _, "records", _, "undelete"] if !reads => Action::RecordSave,
            ["objects", _, "records", _, "quick-actions", _] if !reads => Action::RecordSave,
            ["search"] if reads => Action::Search,
            ["query"] if reads => Action::Query,
            _ if reads => Action::OtherRead,
            _ => Action::OtherWrite,
        }
    }
}

/// Receives the marks. `begin` answers an id that `end` gets back, so
/// overlapping actions of one kind can be told apart. Both must be quick
/// and must not block.
pub trait ActionMarks: Send + Sync {
    fn begin(&self, action: Action) -> u64;
    fn end(&self, action: Action, mark: u64);
}

/// Ends its action's mark when dropped, however the action ends.
pub struct Mark {
    marks: Option<(Arc<dyn ActionMarks>, Action, u64)>,
}

impl Mark {
    pub fn begin(marks: Option<&Arc<dyn ActionMarks>>, action: Action) -> Self {
        Self {
            marks: marks.map(|marks| {
                let id = marks.begin(action);
                (marks.clone(), action, id)
            }),
        }
    }
}

impl Drop for Mark {
    fn drop(&mut self) {
        if let Some((marks, action, id)) = self.marks.take() {
            marks.end(action, id);
        }
    }
}

/// Hands a sync client's step marks to the device's action marks.
pub(crate) struct SyncMarks(pub(crate) Arc<dyn ActionMarks>);

impl StepMarks for SyncMarks {
    fn begin(&self, step: SyncStep) -> u64 {
        self.0.begin(Action::Sync(step))
    }

    fn end(&self, step: SyncStep, mark: u64) {
        self.0.end(Action::Sync(step), mark);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORKSPACE: &str = "/api/v1/workspaces/0190f0a0-0000-7000-8000-000000000001";

    fn of(method: Method, rest: &str) -> &'static str {
        Action::of_request(&method, &format!("{WORKSPACE}{rest}")).name()
    }

    #[test]
    fn requests_are_named_by_their_shape() {
        assert_eq!(
            of(Method::GET, "/objects/custom:client/records?sort=name"),
            "record_list"
        );
        assert_eq!(
            of(Method::POST, "/objects/custom:client/records"),
            "record_save"
        );
        assert_eq!(
            of(Method::GET, "/objects/custom:client/records/42"),
            "record_read"
        );
        assert_eq!(
            of(Method::PATCH, "/objects/custom:client/records/42"),
            "record_save"
        );
        assert_eq!(
            of(Method::DELETE, "/objects/custom:client/records/42"),
            "record_save"
        );
        assert_eq!(
            of(Method::POST, "/objects/custom:client/records/42/undelete"),
            "record_save"
        );
        assert_eq!(
            of(
                Method::POST,
                "/objects/custom:client/records/42/quick-actions/close"
            ),
            "record_save"
        );
        assert_eq!(
            of(Method::GET, "/objects/custom:client/records/42/history"),
            "history"
        );
        assert_eq!(of(Method::GET, "/search"), "search");
        assert_eq!(of(Method::GET, "/query"), "query");
        assert_eq!(of(Method::GET, "/objects"), "other_read");
        assert_eq!(
            of(Method::POST, "/objects/custom:client/fields"),
            "other_write"
        );
        assert_eq!(
            Action::of_request(&Method::GET, "/api/v1/me").name(),
            "other_read"
        );
        assert_eq!(
            Action::of_request(&Method::POST, "/api/v1/workspaces").name(),
            "other_write"
        );
    }

    #[test]
    fn names_are_distinct_and_carry_no_data() {
        let all = Action::all();
        let names: std::collections::HashSet<_> = all.iter().map(|action| action.name()).collect();
        assert_eq!(names.len(), all.len());
        for name in names {
            assert!(
                name.chars().all(|c| c.is_ascii_lowercase() || c == '_'),
                "{name}"
            );
        }
    }

    #[derive(Default)]
    struct Recorded(std::sync::Mutex<Vec<(bool, &'static str)>>);

    impl ActionMarks for Recorded {
        fn begin(&self, action: Action) -> u64 {
            self.0.lock().expect("marks").push((true, action.name()));
            7
        }

        fn end(&self, action: Action, mark: u64) {
            assert_eq!(mark, 7);
            self.0.lock().expect("marks").push((false, action.name()));
        }
    }

    #[test]
    fn a_mark_ends_when_dropped_and_sync_steps_pass_through() {
        let recorded = Arc::new(Recorded::default());
        let marks: Arc<dyn ActionMarks> = recorded.clone();
        {
            let _mark = Mark::begin(Some(&marks), Action::LocalOpen);
        }
        let sync = SyncMarks(marks);
        let id = sync.begin(SyncStep::Push);
        sync.end(SyncStep::Push, id);
        assert_eq!(
            *recorded.0.lock().expect("marks"),
            vec![
                (true, "local_open"),
                (false, "local_open"),
                (true, "sync_push"),
                (false, "sync_push"),
            ]
        );
    }
}
