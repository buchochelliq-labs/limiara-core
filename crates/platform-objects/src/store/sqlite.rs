//! The SQLite object store: the same tables in each workspace's own file
//! (ADR 0013). The file is the tenant boundary; every row still carries
//! `tenant_id` and every query filters on it.

use super::{BinEntry, BinMaster, BinRecord, ObjectStore, ObjectTx};
use crate::query::bin::{self, BinPlan, BinScope};
use crate::query::plan::{AggregatePlan, Cell, CellKind, Param, RecordPlan};
use crate::query::sql::{self, Dialect, Rendered};
use crate::record_files::{RecordFile, RefusedImage};
use crate::translations::{LabelBook, MetadataTranslation, Spoken};
use crate::values::name_key;
use crate::{
    AccessFlags, ActivityKind, ChangeKind, DefinitionStatus, DeleteBehaviour, FieldDefinition,
    FieldType, GranteeKind, HistoryEntry, HistoryKind, IndexValue, ObjectDefinition, ObjectError,
    Origin, PicklistOption, Record, RecordActivity, RecordChange, RecordIndex, RecordQuery,
    RecordShare, RecordSort, RolePermission, Rollup, RollupFunction, RollupQuery, ShareAccess,
    SharingModel, SortDirection, ValidationRule, ENGINE_CONTEXT,
};
use crate::{
    MemberAppearanceChoice, MutationSource, RemoteVersion, ReplicaAppearance, ReplicaDirectory,
    ReplicaLease, SyncPositions,
};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use platform_audit::AuditEvent;
use platform_events::EventEnvelope;
use platform_storage::files::{DiskFiles, FileKey};
use platform_storage::sqlite::{
    append_audit, append_outbox, parse_timestamp, timestamp, SqliteStoreError,
    SqliteTenantDatabases, TenantMigration,
};
use plugin_contract::languages::Language;
use serde_json::Value;
use sqlx::sqlite::SqliteRow;
use sqlx::{QueryBuilder, Row, Sqlite, Transaction};
use std::collections::HashMap;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use uuid::Uuid;

// `FILE_SQLITE_MIGRATIONS`: one entry per file in `migrations/sqlite/`, in
// file-name order, listed by the build script.
include!(concat!(env!("OUT_DIR"), "/sqlite_migrations.rs"));

const SQLITE_MIGRATION_COUNT: usize = FROZEN_SQLITE_MIGRATIONS.len() + FILE_SQLITE_MIGRATIONS.len();

/// The frozen steps, then the steps from `migrations/sqlite/`.
const ALL_SQLITE_MIGRATIONS: [TenantMigration; SQLITE_MIGRATION_COUNT] = {
    // Every slot is overwritten below; the first frozen step only gives
    // the array a value to start from.
    let mut all = [FROZEN_SQLITE_MIGRATIONS[0]; SQLITE_MIGRATION_COUNT];
    let mut index = 0;
    while index < FROZEN_SQLITE_MIGRATIONS.len() {
        all[index] = FROZEN_SQLITE_MIGRATIONS[index];
        index += 1;
    }
    let mut file = 0;
    while file < FILE_SQLITE_MIGRATIONS.len() {
        all[index + file] = FILE_SQLITE_MIGRATIONS[file];
        file += 1;
    }
    all
};

/// The number an id starts with (`NNNN_name`), at compile time.
const fn step_number(id: &str) -> u32 {
    let bytes = id.as_bytes();
    let mut number = 0;
    let mut index = 0;
    while index < 4 {
        assert!(
            bytes[index].is_ascii_digit(),
            "an id starts with four digits"
        );
        number = number * 10 + (bytes[index] - b'0') as u32;
        index += 1;
    }
    number
}

// The build script refuses a file in `migrations/sqlite/` numbered at or
// below the last frozen step, by a number it holds. This stops the build
// when that number and the frozen list disagree.
const _: () = assert!(
    step_number(FROZEN_SQLITE_MIGRATIONS[FROZEN_SQLITE_MIGRATIONS.len() - 1].id)
        == FILE_SQLITE_MIGRATIONS_ABOVE,
    "LAST_FROZEN_STEP in build.rs is the number of the last frozen step"
);

/// Engine tables in every workspace file: the steps written before
/// migrations moved to files ([`FROZEN_SQLITE_MIGRATIONS`]), then one step
/// per file in `migrations/sqlite/`, in file-name order. A new step is a new
/// file there (`migrations/sqlite/README.md`); nothing in this file is
/// edited to add one.
pub const SQLITE_MIGRATIONS: &[TenantMigration] = &ALL_SQLITE_MIGRATIONS;

/// The steps written before migrations moved to one file each. This list
/// is closed: nothing is added to it, and no step in it is edited, because
/// every workspace file records a checksum of each step's SQL and refuses
/// to open when one differs. `the_frozen_sqlite_migrations_are_unchanged`
/// fails on any change here.
const FROZEN_SQLITE_MIGRATIONS: &[TenantMigration] = &[
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0001_object_engine",
        sql: r#"
CREATE TABLE object_definitions (
  tenant_id TEXT NOT NULL,
  id TEXT NOT NULL,
  api_name TEXT NOT NULL,
  label TEXT NOT NULL,
  plural_label TEXT NOT NULL,
  description TEXT,
  origin TEXT NOT NULL CHECK (origin IN ('workspace', 'plugin')),
  owner_plugin TEXT,
  key_prefix TEXT NOT NULL,
  name_label TEXT NOT NULL,
  sharing_model TEXT NOT NULL CHECK (sharing_model IN ('private', 'read', 'read_write')),
  searchable INTEGER NOT NULL,
  in_navigation INTEGER NOT NULL,
  status TEXT NOT NULL CHECK (status IN ('active', 'deleted')),
  record_sequence INTEGER NOT NULL DEFAULT 0,
  version INTEGER NOT NULL CHECK (version >= 1),
  created_at TEXT NOT NULL,
  created_by TEXT,
  updated_at TEXT NOT NULL,
  updated_by TEXT,
  deleted_at TEXT,
  PRIMARY KEY (tenant_id, id),
  UNIQUE (tenant_id, api_name),
  UNIQUE (tenant_id, key_prefix)
);
CREATE TABLE field_definitions (
  tenant_id TEXT NOT NULL,
  id TEXT NOT NULL,
  object_id TEXT NOT NULL,
  api_name TEXT NOT NULL,
  label TEXT NOT NULL,
  description TEXT,
  field_type TEXT NOT NULL,
  origin TEXT NOT NULL,
  required INTEGER NOT NULL,
  unique_value INTEGER NOT NULL,
  indexed INTEGER NOT NULL,
  searchable INTEGER NOT NULL,
  max_length INTEGER,
  scale INTEGER,
  options TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(options)),
  default_value TEXT CHECK (default_value IS NULL OR json_valid(default_value)),
  reference_object_id TEXT,
  delete_behaviour TEXT,
  position INTEGER NOT NULL,
  status TEXT NOT NULL CHECK (status IN ('active', 'deleted')),
  version INTEGER NOT NULL CHECK (version >= 1),
  created_at TEXT NOT NULL,
  created_by TEXT,
  updated_at TEXT NOT NULL,
  updated_by TEXT,
  deleted_at TEXT,
  PRIMARY KEY (tenant_id, id),
  UNIQUE (tenant_id, object_id, api_name)
);
CREATE INDEX field_definitions_object_idx ON field_definitions (tenant_id, object_id, position);
CREATE TABLE object_permissions (
  tenant_id TEXT NOT NULL,
  object_id TEXT NOT NULL,
  role_id TEXT NOT NULL,
  can_read INTEGER NOT NULL,
  can_create INTEGER NOT NULL,
  can_edit INTEGER NOT NULL,
  can_delete INTEGER NOT NULL,
  view_all INTEGER NOT NULL,
  modify_all INTEGER NOT NULL,
  updated_at TEXT NOT NULL,
  updated_by TEXT,
  PRIMARY KEY (tenant_id, object_id, role_id)
);
CREATE TABLE records (
  tenant_id TEXT NOT NULL,
  id TEXT NOT NULL,
  object_id TEXT NOT NULL,
  public_id TEXT NOT NULL,
  name TEXT NOT NULL,
  name_key TEXT NOT NULL,
  owner_id TEXT,
  record_type_id TEXT,
  data TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(data) AND json_type(data) = 'object'),
  version INTEGER NOT NULL CHECK (version >= 1),
  created_at TEXT NOT NULL,
  created_by TEXT,
  updated_at TEXT NOT NULL,
  updated_by TEXT,
  touched_at TEXT NOT NULL,
  archived_at TEXT,
  deleted_at TEXT,
  PRIMARY KEY (tenant_id, id),
  UNIQUE (tenant_id, public_id)
);
CREATE INDEX records_object_name_idx ON records (tenant_id, object_id, name_key, id);
CREATE INDEX records_object_created_idx ON records (tenant_id, object_id, created_at, id);
CREATE INDEX records_object_updated_idx ON records (tenant_id, object_id, updated_at, id);
CREATE INDEX records_object_owner_idx ON records (tenant_id, object_id, owner_id);
CREATE INDEX records_touched_idx ON records (tenant_id, touched_at, id);
CREATE TABLE record_index (
  tenant_id TEXT NOT NULL,
  field_id TEXT NOT NULL,
  record_id TEXT NOT NULL,
  text_value TEXT,
  number_value REAL,
  time_value TEXT,
  CHECK ((text_value IS NOT NULL) + (number_value IS NOT NULL) + (time_value IS NOT NULL) = 1)
);
CREATE INDEX record_index_text_idx ON record_index (tenant_id, field_id, text_value, record_id) WHERE text_value IS NOT NULL;
CREATE INDEX record_index_number_idx ON record_index (tenant_id, field_id, number_value, record_id) WHERE number_value IS NOT NULL;
CREATE INDEX record_index_time_idx ON record_index (tenant_id, field_id, time_value, record_id) WHERE time_value IS NOT NULL;
CREATE INDEX record_index_record_idx ON record_index (tenant_id, record_id);
CREATE TABLE record_unique (
  tenant_id TEXT NOT NULL,
  field_id TEXT NOT NULL,
  value_key TEXT NOT NULL,
  record_id TEXT NOT NULL,
  PRIMARY KEY (tenant_id, field_id, value_key)
);
CREATE INDEX record_unique_record_idx ON record_unique (tenant_id, record_id);
CREATE TABLE record_references (
  tenant_id TEXT NOT NULL,
  field_id TEXT NOT NULL,
  record_id TEXT NOT NULL,
  target_id TEXT NOT NULL,
  PRIMARY KEY (tenant_id, field_id, record_id)
);
CREATE INDEX record_references_target_idx ON record_references (tenant_id, target_id, field_id, record_id);
"#,
    },
    // Record ownership and sharing (ADR 0016). Reporting lines live in the
    // kernel, which passes each caller's reports to the engine.
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0002_record_sharing",
        sql: r#"
ALTER TABLE object_definitions ADD COLUMN grant_hierarchy INTEGER NOT NULL DEFAULT 1 CHECK (grant_hierarchy IN (0, 1));
CREATE TABLE record_shares (
  tenant_id TEXT NOT NULL,
  record_id TEXT NOT NULL,
  grantee_kind TEXT NOT NULL CHECK (grantee_kind IN ('user', 'role')),
  grantee_id TEXT NOT NULL,
  access TEXT NOT NULL CHECK (access IN ('read', 'edit')),
  reason TEXT NOT NULL DEFAULT 'manual' CHECK (reason IN ('manual')),
  created_at TEXT NOT NULL,
  created_by TEXT,
  PRIMARY KEY (tenant_id, record_id, grantee_kind, grantee_id)
);
CREATE INDEX record_shares_grantee_idx ON record_shares (tenant_id, grantee_kind, grantee_id, record_id);
"#,
    },
    // Field history tracking (ADR 0017).
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0003_field_history",
        sql: r#"
ALTER TABLE object_definitions ADD COLUMN track_history INTEGER NOT NULL DEFAULT 0 CHECK (track_history IN (0, 1));
ALTER TABLE field_definitions ADD COLUMN track_history INTEGER NOT NULL DEFAULT 0 CHECK (track_history IN (0, 1));
CREATE TABLE record_history (
  tenant_id TEXT NOT NULL,
  id TEXT NOT NULL,
  record_id TEXT NOT NULL,
  object_id TEXT NOT NULL,
  kind TEXT NOT NULL CHECK (kind IN ('created', 'changed', 'deleted', 'undeleted')),
  field TEXT,
  old_value TEXT CHECK (old_value IS NULL OR json_valid(old_value)),
  new_value TEXT CHECK (new_value IS NULL OR json_valid(new_value)),
  changed_at TEXT NOT NULL,
  changed_by TEXT,
  correlation_id TEXT,
  PRIMARY KEY (tenant_id, id),
  CHECK ((kind = 'changed') = (field IS NOT NULL))
);
CREATE INDEX record_history_record_idx ON record_history (tenant_id, record_id, changed_at DESC, id DESC);
-- The store only ever inserts history. Unlike PostgreSQL there is no
-- separate application role to revoke from: the file belongs to the
-- workspace's process.
"#,
    },
    // Change data capture and incremental sync (ADR 0018). SQLite has one
    // writer at a time, so positions follow commit order by construction.
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0004_change_data_capture",
        sql: r#"
CREATE TABLE change_counters (
  tenant_id TEXT PRIMARY KEY,
  last_position INTEGER NOT NULL DEFAULT 0 CHECK (last_position >= 0),
  expired_through INTEGER NOT NULL DEFAULT 0 CHECK (expired_through >= 0)
);
CREATE TABLE record_changes (
  tenant_id TEXT NOT NULL,
  position INTEGER NOT NULL CHECK (position >= 1),
  record_id TEXT NOT NULL,
  object_id TEXT NOT NULL,
  public_id TEXT NOT NULL,
  kind TEXT NOT NULL CHECK (kind IN ('created', 'updated', 'deleted', 'undeleted')),
  fields TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(fields) AND json_type(fields) = 'array'),
  changed_at TEXT NOT NULL,
  changed_by TEXT,
  correlation_id TEXT,
  PRIMARY KEY (tenant_id, position)
);
CREATE INDEX record_changes_time_idx ON record_changes (tenant_id, changed_at, position);
CREATE INDEX records_object_touched_idx ON records (tenant_id, object_id, touched_at, id);
"#,
    },
    // Global search (ADR 0020): terms compare as bytes, like PostgreSQL's
    // COLLATE "C", so prefix ranges behave the same on both backends.
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0005_record_search",
        sql: r#"
CREATE TABLE record_search_terms (
  tenant_id TEXT NOT NULL,
  term TEXT NOT NULL COLLATE BINARY CHECK (length(term) BETWEEN 1 AND 40),
  record_id TEXT NOT NULL,
  weight INTEGER NOT NULL CHECK (weight BETWEEN 1 AND 3),
  PRIMARY KEY (tenant_id, term, record_id)
);
CREATE INDEX record_search_terms_record_idx ON record_search_terms (tenant_id, record_id);
"#,
    },
    // Validation rules (ADR 0021).
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0006_validation_rules",
        sql: r#"
CREATE TABLE validation_rules (
  tenant_id TEXT NOT NULL,
  id TEXT NOT NULL,
  object_id TEXT NOT NULL,
  name TEXT NOT NULL CHECK (length(name) BETWEEN 1 AND 63),
  description TEXT CHECK (length(description) <= 1000),
  condition TEXT NOT NULL CHECK (length(condition) BETWEEN 1 AND 3900),
  message TEXT NOT NULL CHECK (length(message) BETWEEN 1 AND 255),
  error_field TEXT,
  active INTEGER NOT NULL DEFAULT 1,
  version INTEGER NOT NULL DEFAULT 1 CHECK (version >= 1),
  created_at TEXT NOT NULL,
  created_by TEXT,
  updated_at TEXT NOT NULL,
  updated_by TEXT,
  PRIMARY KEY (tenant_id, id),
  UNIQUE (tenant_id, object_id, name)
);
"#,
    },
    // Formula fields (ADR 0021): computed when read, never stored.
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0007_formula_fields",
        sql: r#"
ALTER TABLE field_definitions ADD COLUMN formula TEXT CHECK (formula IS NULL OR length(formula) BETWEEN 1 AND 3900);
ALTER TABLE field_definitions ADD COLUMN formula_type TEXT;
"#,
    },
    // Record-triggered automations (ADR 0022).
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0008_automations",
        sql: r#"
CREATE TABLE automations (
  tenant_id TEXT NOT NULL,
  id TEXT NOT NULL,
  object_id TEXT NOT NULL,
  name TEXT NOT NULL CHECK (length(name) BETWEEN 1 AND 63),
  description TEXT CHECK (length(description) <= 1000),
  trigger TEXT NOT NULL CHECK (trigger IN ('create', 'update', 'create_or_update')),
  timing TEXT NOT NULL CHECK (timing IN ('before_save', 'after_save')),
  condition TEXT CHECK (length(condition) BETWEEN 1 AND 3900),
  actions TEXT NOT NULL CHECK (json_valid(actions) AND json_type(actions) = 'array'),
  active INTEGER NOT NULL DEFAULT 1,
  version INTEGER NOT NULL DEFAULT 1 CHECK (version >= 1),
  created_at TEXT NOT NULL,
  created_by TEXT,
  updated_at TEXT NOT NULL,
  updated_by TEXT,
  PRIMARY KEY (tenant_id, id),
  UNIQUE (tenant_id, object_id, name)
);
"#,
    },
    // Automation run history and triggers on delete and restore (ADR 0022 §5).
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0009_automation_runs",
        sql: r#"
CREATE TABLE automations_next (
  tenant_id TEXT NOT NULL,
  id TEXT NOT NULL,
  object_id TEXT NOT NULL,
  name TEXT NOT NULL CHECK (length(name) BETWEEN 1 AND 63),
  description TEXT CHECK (length(description) <= 1000),
  trigger TEXT NOT NULL CHECK (trigger IN ('create', 'update', 'create_or_update', 'delete', 'undelete')),
  timing TEXT NOT NULL CHECK (timing IN ('before_save', 'after_save')),
  condition TEXT CHECK (length(condition) BETWEEN 1 AND 3900),
  actions TEXT NOT NULL CHECK (json_valid(actions) AND json_type(actions) = 'array'),
  active INTEGER NOT NULL DEFAULT 1,
  version INTEGER NOT NULL DEFAULT 1 CHECK (version >= 1),
  created_at TEXT NOT NULL,
  created_by TEXT,
  updated_at TEXT NOT NULL,
  updated_by TEXT,
  PRIMARY KEY (tenant_id, id),
  UNIQUE (tenant_id, object_id, name)
);
INSERT INTO automations_next SELECT tenant_id, id, object_id, name, description, trigger, timing,
  condition, actions, active, version, created_at, created_by, updated_at, updated_by FROM automations;
DROP TABLE automations;
ALTER TABLE automations_next RENAME TO automations;
CREATE TABLE automation_runs (
  tenant_id TEXT NOT NULL,
  id TEXT NOT NULL,
  automation_id TEXT NOT NULL,
  object_id TEXT NOT NULL,
  record TEXT NOT NULL CHECK (length(record) BETWEEN 1 AND 40),
  event TEXT NOT NULL CHECK (event IN ('create', 'update', 'delete', 'undelete')),
  outcome TEXT NOT NULL CHECK (outcome IN ('succeeded', 'failed')),
  detail TEXT CHECK (length(detail) <= 2000),
  saves INTEGER NOT NULL DEFAULT 0 CHECK (saves >= 0),
  ran_at TEXT NOT NULL,
  ran_by TEXT,
  correlation_id TEXT,
  PRIMARY KEY (tenant_id, id)
);
CREATE INDEX automation_runs_automation_idx ON automation_runs (tenant_id, automation_id, ran_at, id);
CREATE INDEX automation_runs_ran_at_idx ON automation_runs (tenant_id, ran_at);
"#,
    },
    // Background and scheduled automations (ADR 0022 §6).
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0010_automation_jobs",
        sql: r#"
CREATE TABLE automations_next (
  tenant_id TEXT NOT NULL,
  id TEXT NOT NULL,
  object_id TEXT NOT NULL,
  name TEXT NOT NULL CHECK (length(name) BETWEEN 1 AND 63),
  description TEXT CHECK (length(description) <= 1000),
  trigger TEXT NOT NULL CHECK (trigger IN ('create', 'update', 'create_or_update', 'delete', 'undelete')),
  timing TEXT NOT NULL CHECK (timing IN ('before_save', 'after_save', 'async', 'scheduled')),
  condition TEXT CHECK (length(condition) BETWEEN 1 AND 3900),
  actions TEXT NOT NULL CHECK (json_valid(actions) AND json_type(actions) = 'array'),
  schedule TEXT CHECK (schedule IS NULL OR (json_valid(schedule) AND json_type(schedule) = 'object')),
  active INTEGER NOT NULL DEFAULT 1,
  version INTEGER NOT NULL DEFAULT 1 CHECK (version >= 1),
  created_at TEXT NOT NULL,
  created_by TEXT,
  updated_at TEXT NOT NULL,
  updated_by TEXT,
  PRIMARY KEY (tenant_id, id),
  UNIQUE (tenant_id, object_id, name)
);
INSERT INTO automations_next SELECT tenant_id, id, object_id, name, description, trigger, timing,
  condition, actions, NULL, active, version, created_at, created_by, updated_at, updated_by FROM automations;
DROP TABLE automations;
ALTER TABLE automations_next RENAME TO automations;
CREATE TABLE automation_jobs (
  tenant_id TEXT NOT NULL,
  id TEXT NOT NULL,
  automation_id TEXT NOT NULL,
  object_id TEXT NOT NULL,
  record_id TEXT NOT NULL,
  record TEXT NOT NULL CHECK (length(record) BETWEEN 1 AND 40),
  event TEXT NOT NULL CHECK (event IN ('create', 'update', 'delete', 'undelete')),
  scheduled INTEGER NOT NULL,
  due_at TEXT NOT NULL,
  status TEXT NOT NULL CHECK (status IN ('pending', 'running', 'succeeded', 'failed', 'cancelled')),
  attempts INTEGER NOT NULL DEFAULT 0 CHECK (attempts >= 0),
  locked_until TEXT,
  last_error TEXT CHECK (length(last_error) <= 2000),
  depth INTEGER NOT NULL DEFAULT 0 CHECK (depth >= 0),
  actor_id TEXT NOT NULL,
  correlation_id TEXT NOT NULL,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  PRIMARY KEY (tenant_id, id)
);
CREATE UNIQUE INDEX automation_jobs_scheduled_idx ON automation_jobs (tenant_id, automation_id, record_id)
  WHERE scheduled AND status = 'pending';
CREATE INDEX automation_jobs_automation_idx ON automation_jobs (tenant_id, automation_id, created_at);
CREATE INDEX automation_jobs_due_idx ON automation_jobs (tenant_id, due_at) WHERE status IN ('pending', 'running');
"#,
    },
    // Bulk jobs (ADR 0023 §2).
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0011_bulk_jobs",
        sql: r#"
CREATE TABLE bulk_jobs (
  tenant_id TEXT NOT NULL,
  id TEXT NOT NULL,
  object TEXT NOT NULL CHECK (length(object) BETWEEN 1 AND 128),
  operation TEXT NOT NULL CHECK (operation IN ('insert', 'update', 'delete')),
  status TEXT NOT NULL CHECK (status IN ('queued', 'running', 'completed', 'aborted')),
  total INTEGER NOT NULL CHECK (total >= 0),
  succeeded INTEGER NOT NULL DEFAULT 0 CHECK (succeeded >= 0),
  failed INTEGER NOT NULL DEFAULT 0 CHECK (failed >= 0),
  actor_id TEXT NOT NULL,
  correlation_id TEXT NOT NULL,
  locked_until TEXT,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  completed_at TEXT,
  PRIMARY KEY (tenant_id, id)
);
CREATE INDEX bulk_jobs_due_idx ON bulk_jobs (tenant_id, updated_at) WHERE status IN ('queued', 'running');
CREATE TABLE bulk_job_rows (
  tenant_id TEXT NOT NULL,
  job_id TEXT NOT NULL,
  row_index INTEGER NOT NULL CHECK (row_index >= 0),
  input TEXT NOT NULL CHECK (json_valid(input) AND json_type(input) = 'object'),
  status TEXT NOT NULL CHECK (status IN ('pending', 'succeeded', 'failed')),
  record TEXT,
  errors TEXT CHECK (errors IS NULL OR json_valid(errors)),
  PRIMARY KEY (tenant_id, job_id, row_index)
);
CREATE INDEX bulk_job_rows_pending_idx ON bulk_job_rows (tenant_id, job_id, row_index) WHERE status = 'pending';
"#,
    },
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0012_formula_index_marks",
        sql: r#"
CREATE TABLE formula_index_marks (
  tenant_id TEXT NOT NULL,
  object_id TEXT NOT NULL,
  indexed_at TEXT NOT NULL,
  PRIMARY KEY (tenant_id, object_id)
);
"#,
    },
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0013_master_detail",
        sql: r#"
ALTER TABLE records ADD COLUMN deleted_with TEXT;
CREATE INDEX records_deleted_with_idx ON records (tenant_id, deleted_with) WHERE deleted_with IS NOT NULL;
"#,
    },
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0014_rollup_summaries",
        sql: r#"
ALTER TABLE field_definitions ADD COLUMN rollup_function TEXT
  CHECK (rollup_function IS NULL OR rollup_function IN ('count', 'sum', 'min', 'max'));
ALTER TABLE field_definitions ADD COLUMN rollup_relationship_id TEXT;
ALTER TABLE field_definitions ADD COLUMN rollup_field_id TEXT;
"#,
    },
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0015_reports",
        sql: r#"
CREATE TABLE reports (
  tenant_id TEXT NOT NULL,
  id TEXT NOT NULL,
  name TEXT NOT NULL CHECK (length(name) BETWEEN 1 AND 80),
  description TEXT CHECK (description IS NULL OR length(description) <= 1000),
  query TEXT NOT NULL CHECK (length(query) BETWEEN 1 AND 10000),
  chart TEXT NOT NULL CHECK (chart IN ('table', 'bar', 'line', 'pie', 'metric')),
  label_column TEXT,
  value_column TEXT,
  visibility TEXT NOT NULL CHECK (visibility IN ('private', 'workspace')),
  owner_id TEXT NOT NULL,
  version INTEGER NOT NULL CHECK (version >= 1),
  created_at TEXT NOT NULL,
  created_by TEXT,
  updated_at TEXT NOT NULL,
  updated_by TEXT,
  PRIMARY KEY (tenant_id, id)
);
CREATE INDEX reports_visibility_idx ON reports (tenant_id, visibility, owner_id);
"#,
    },
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0016_lookup_filters",
        sql: r#"
ALTER TABLE field_definitions ADD COLUMN lookup_filter TEXT
  CHECK (lookup_filter IS NULL OR length(lookup_filter) BETWEEN 1 AND 1000);
"#,
    },
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0017_metadata_version",
        sql: r#"
ALTER TABLE change_counters ADD COLUMN metadata_version INTEGER NOT NULL DEFAULT 0
  CHECK (metadata_version >= 0);
"#,
    },
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0018_replica",
        sql: r#"
-- A synced device's replica (ADR 0024 §3): the server version each record
-- last took, so a local edit shows as the record's version moving past it,
-- and lookups waiting for a target the replica does not hold yet.
CREATE TABLE replica_versions (
  tenant_id TEXT NOT NULL,
  record_id TEXT NOT NULL,
  version INTEGER NOT NULL CHECK (version >= 1),
  PRIMARY KEY (tenant_id, record_id)
);
CREATE TABLE replica_pending_references (
  tenant_id TEXT NOT NULL,
  record_id TEXT NOT NULL,
  target_public_id TEXT NOT NULL,
  PRIMARY KEY (tenant_id, record_id, target_public_id)
);
CREATE INDEX replica_pending_references_target_idx
  ON replica_pending_references (tenant_id, target_public_id);
"#,
    },
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0019_replica_sync",
        sql: r#"
-- Whether the server had a replica record in its recycle bin, so a restore
-- on the device pushes as one, and where the replica's push and pull stand.
ALTER TABLE replica_versions ADD COLUMN deleted INTEGER NOT NULL DEFAULT 0
  CHECK (deleted IN (0, 1));
CREATE TABLE replica_sync (
  tenant_id TEXT NOT NULL PRIMARY KEY,
  pushed_position INTEGER NOT NULL CHECK (pushed_position >= 0),
  pulled_position INTEGER CHECK (pulled_position >= 0),
  metadata_version INTEGER CHECK (metadata_version >= 0)
);
"#,
    },
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0020_replica_through",
        sql: r#"
-- The device's change-log position each record took the server's copy at:
-- the member's changes after it are what the record still has to send.
ALTER TABLE replica_versions ADD COLUMN through_position INTEGER NOT NULL DEFAULT 0
  CHECK (through_position >= 0);
"#,
    },
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0021_replica_bases",
        sql: r#"
-- The value each field had in the server's copy before the member first
-- changed it, for a three-way merge when the server changed the record too.
-- Only changed fields of records with unpushed edits are kept.
CREATE TABLE replica_bases (
  tenant_id TEXT NOT NULL,
  record_id TEXT NOT NULL,
  field TEXT NOT NULL,
  value TEXT NOT NULL,
  PRIMARY KEY (tenant_id, record_id, field)
);
"#,
    },
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0022_replica_lease",
        sql: r#"
-- The replica's offline lease (ADR 0024 §4): the limit the server set and
-- when the device last reached the server. Past the limit, the replica
-- refuses the member until the next contact.
ALTER TABLE replica_sync ADD COLUMN offline_limit_seconds INTEGER
  CHECK (offline_limit_seconds IS NULL OR offline_limit_seconds > 0);
ALTER TABLE replica_sync ADD COLUMN last_contact_at TEXT;
-- The latest device time seen, so turning the clock back cannot reopen a
-- lease that has run out.
ALTER TABLE replica_sync ADD COLUMN clock_seen_at TEXT;
"#,
    },
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0023_replica_directory",
        sql: r#"
-- The workspace's members and roles as the replica last took them (ADR
-- 0024, "Offline directory"): names only, so records can name people and
-- roles offline. Replaced whole at each sync.
CREATE TABLE replica_members (
  tenant_id TEXT NOT NULL,
  user_id TEXT NOT NULL,
  name TEXT NOT NULL,
  PRIMARY KEY (tenant_id, user_id)
);
CREATE TABLE replica_roles (
  tenant_id TEXT NOT NULL,
  role_id TEXT NOT NULL,
  name TEXT NOT NULL,
  PRIMARY KEY (tenant_id, role_id)
);
"#,
    },
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0024_replica_trusted_contact",
        sql: r#"
-- The device's monotonic clock at the last contact (ADR 0024, "Trusted
-- elapsed time"): the boot it belongs to and the milliseconds since it.
ALTER TABLE replica_sync ADD COLUMN contact_boot TEXT;
ALTER TABLE replica_sync ADD COLUMN contact_since_boot_ms INTEGER
  CHECK (contact_since_boot_ms IS NULL OR contact_since_boot_ms >= 0);
"#,
    },
    // Quick actions (ADR 0032): per-object shortcuts to the record forms.
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0025_quick_actions",
        sql: r#"
CREATE TABLE quick_actions (
  tenant_id TEXT NOT NULL,
  id TEXT NOT NULL,
  object_id TEXT NOT NULL,
  name TEXT NOT NULL CHECK (length(name) BETWEEN 1 AND 63),
  label TEXT NOT NULL CHECK (length(label) BETWEEN 1 AND 80),
  kind TEXT NOT NULL CHECK (kind IN ('update', 'create')),
  position INTEGER NOT NULL CHECK (position >= 0),
  target_object_id TEXT,
  target_field TEXT,
  fields TEXT NOT NULL CHECK (json_valid(fields) AND json_type(fields) = 'array'
    AND json_array_length(fields) BETWEEN 1 AND 20),
  presets TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(presets) AND json_type(presets) = 'object'),
  version INTEGER NOT NULL DEFAULT 1 CHECK (version >= 1),
  created_at TEXT NOT NULL,
  created_by TEXT,
  updated_at TEXT NOT NULL,
  updated_by TEXT,
  CHECK ((kind = 'create') = (target_object_id IS NOT NULL AND target_field IS NOT NULL)),
  CHECK ((target_object_id IS NULL) = (target_field IS NULL)),
  PRIMARY KEY (tenant_id, id),
  UNIQUE (tenant_id, object_id, name)
);
CREATE INDEX quick_actions_target_idx ON quick_actions (tenant_id, target_object_id)
  WHERE target_object_id IS NOT NULL;
"#,
    },
    // Related-to fields (ADR 0033 §1): the objects each one allows, in
    // order. Values and their target index are those of lookups.
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0026_related_to",
        sql: r#"
CREATE TABLE field_reference_objects (
  tenant_id TEXT NOT NULL,
  field_id TEXT NOT NULL,
  object_id TEXT NOT NULL,
  position INTEGER NOT NULL CHECK (position BETWEEN 0 AND 9),
  PRIMARY KEY (tenant_id, field_id, object_id),
  UNIQUE (tenant_id, field_id, position)
);
CREATE INDEX field_reference_objects_object_idx
  ON field_reference_objects (tenant_id, object_id, field_id);
"#,
    },
    // Plugin-declared objects (ADR 0033 §2): suspended while their plugin
    // is not enabled, and found by their owner when it is enabled again.
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0027_plugin_objects",
        sql: r#"
ALTER TABLE object_definitions ADD COLUMN suspended INTEGER NOT NULL DEFAULT 0
  CHECK (suspended IN (0, 1));
CREATE INDEX object_definitions_owner_plugin_idx
  ON object_definitions (tenant_id, owner_plugin) WHERE owner_plugin IS NOT NULL;
"#,
    },
    // Related actions (ADR 0033 §3): create quick actions a plugin object
    // offers to every object entering one of its related-to fields'
    // allowlists, with the objects already offered them.
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0028_related_actions",
        sql: r#"
CREATE TABLE related_actions (
  tenant_id TEXT NOT NULL,
  id TEXT NOT NULL,
  object_id TEXT NOT NULL,
  field_id TEXT NOT NULL,
  owner_plugin TEXT NOT NULL,
  name TEXT NOT NULL CHECK (length(name) BETWEEN 1 AND 63),
  label TEXT NOT NULL CHECK (length(label) BETWEEN 1 AND 80),
  fields TEXT NOT NULL CHECK (json_valid(fields) AND json_type(fields) = 'array'
    AND json_array_length(fields) BETWEEN 1 AND 20),
  presets TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(presets) AND json_type(presets) = 'object'),
  offered_to TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(offered_to) AND json_type(offered_to) = 'array'),
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  PRIMARY KEY (tenant_id, id),
  UNIQUE (tenant_id, field_id, name)
);
CREATE INDEX related_actions_object_idx ON related_actions (tenant_id, object_id);
"#,
    },
    // Timeline sources (ADR 0033 §4): how a plugin object's records appear
    // on the Activity timeline of the records they point at.
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0029_timeline_sources",
        sql: r#"
CREATE TABLE timeline_sources (
  tenant_id TEXT NOT NULL,
  object_id TEXT NOT NULL,
  owner_plugin TEXT NOT NULL,
  through TEXT NOT NULL CHECK (json_valid(through) AND json_type(through) = 'array'
    AND json_array_length(through) BETWEEN 1 AND 5),
  date_field_id TEXT NOT NULL,
  open_kind TEXT CHECK (open_kind IN ('field_equals', 'upcoming')),
  open_field_id TEXT,
  open_value TEXT,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  PRIMARY KEY (tenant_id, object_id),
  CHECK ((open_kind IS 'field_equals') = (open_field_id IS NOT NULL AND open_value IS NOT NULL))
);
"#,
    },
    // Change sources (#233): where each history entry's change came from.
    // Entries written before keep both columns null and read as unknown.
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0030_change_sources",
        sql: r#"
ALTER TABLE record_history ADD COLUMN source_kind TEXT CHECK (source_kind IN ('web',
  'api_client', 'device', 'automation', 'quick_action', 'assistant', 'import', 'system'));
ALTER TABLE record_history ADD COLUMN source_detail TEXT CHECK (source_detail IS NULL
  OR (source_kind IS NOT NULL AND length(source_detail) BETWEEN 1 AND 64));
"#,
    },
    // Archiving records (ADR 0035 G1): two lifecycle kinds in history.
    // SQLite cannot change a CHECK in place, so the table is rebuilt with
    // its rows, as the automation steps rebuild theirs.
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0031_record_archive",
        sql: r#"
CREATE TABLE record_history_next (
  tenant_id TEXT NOT NULL,
  id TEXT NOT NULL,
  record_id TEXT NOT NULL,
  object_id TEXT NOT NULL,
  kind TEXT NOT NULL CHECK (kind IN ('created', 'changed', 'deleted', 'undeleted', 'archived',
    'unarchived')),
  field TEXT,
  old_value TEXT CHECK (old_value IS NULL OR json_valid(old_value)),
  new_value TEXT CHECK (new_value IS NULL OR json_valid(new_value)),
  changed_at TEXT NOT NULL,
  changed_by TEXT,
  correlation_id TEXT,
  source_kind TEXT CHECK (source_kind IN ('web', 'api_client', 'device', 'automation',
    'quick_action', 'assistant', 'import', 'system')),
  source_detail TEXT CHECK (source_detail IS NULL
    OR (source_kind IS NOT NULL AND length(source_detail) BETWEEN 1 AND 64)),
  PRIMARY KEY (tenant_id, id),
  CHECK ((kind = 'changed') = (field IS NOT NULL))
);
INSERT INTO record_history_next SELECT tenant_id, id, record_id, object_id, kind, field, old_value,
  new_value, changed_at, changed_by, correlation_id, source_kind, source_detail FROM record_history;
DROP TABLE record_history;
ALTER TABLE record_history_next RENAME TO record_history;
CREATE INDEX record_history_record_idx ON record_history (tenant_id, record_id, changed_at DESC, id DESC);
CREATE INDEX records_tenant_archived_idx ON records (tenant_id, object_id, archived_at, id)
  WHERE archived_at IS NOT NULL AND deleted_at IS NULL;
"#,
    },
    // The assistant policy (ADR 0034 §4): the workspace switch and each
    // object's settings, all off until an administrator turns them on.
    // Fields and quick actions are kept by id.
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0032_assistant_policy",
        sql: r#"
CREATE TABLE assistant_settings (
  tenant_id TEXT NOT NULL PRIMARY KEY,
  enabled INTEGER NOT NULL DEFAULT 0 CHECK (enabled IN (0, 1)),
  version INTEGER NOT NULL DEFAULT 1 CHECK (version >= 1),
  updated_at TEXT NOT NULL,
  updated_by TEXT
);
CREATE TABLE assistant_object_policies (
  tenant_id TEXT NOT NULL,
  object_id TEXT NOT NULL,
  exposed INTEGER NOT NULL DEFAULT 0 CHECK (exposed IN (0, 1)),
  writable INTEGER NOT NULL DEFAULT 0 CHECK (writable IN (0, 1)),
  indexable INTEGER NOT NULL DEFAULT 0 CHECK (indexable IN (0, 1)),
  exclude_name INTEGER NOT NULL DEFAULT 0 CHECK (exclude_name IN (0, 1)),
  excluded_field_ids TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(excluded_field_ids)
    AND json_type(excluded_field_ids) = 'array'),
  offered_action_ids TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(offered_action_ids)
    AND json_type(offered_action_ids) = 'array' AND json_array_length(offered_action_ids) <= 10),
  version INTEGER NOT NULL DEFAULT 1 CHECK (version >= 1),
  updated_at TEXT NOT NULL,
  updated_by TEXT,
  CHECK (exposed = 1 OR writable = 0),
  CHECK (exposed = 1 OR indexable = 0),
  CHECK (exposed = 1 OR json_array_length(offered_action_ids) = 0),
  PRIMARY KEY (tenant_id, object_id)
);
"#,
    },
    // Field-level permissions (G5 of ADR 0035): the permission a member
    // needs to read a field's values, and the one they need to change them.
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0033_field_permissions",
        sql: r#"
ALTER TABLE field_definitions ADD COLUMN read_permission TEXT
  CHECK (read_permission IS NULL OR length(read_permission) BETWEEN 3 AND 120);
ALTER TABLE field_definitions ADD COLUMN write_permission TEXT
  CHECK (write_permission IS NULL OR (length(write_permission) BETWEEN 3 AND 120
    AND field_type NOT IN ('formula', 'rollup')));
"#,
    },
    // Record draft settings (ADR 0036 §9): the workspace's draft expiry.
    // Drafts themselves live in the member's browser or, on a device, in
    // a table of their own (slice 3); none of them is engine data.
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0034_record_draft_settings",
        sql: r#"
CREATE TABLE record_draft_settings (
  tenant_id TEXT NOT NULL PRIMARY KEY,
  expiry_days INTEGER NOT NULL CHECK (expiry_days BETWEEN 1 AND 90),
  version INTEGER NOT NULL DEFAULT 1 CHECK (version >= 1),
  updated_at TEXT NOT NULL,
  updated_by TEXT
);
"#,
    },
    // The recycle bin (ADR 0035 G2, G3): the purge's oldest-first scan, its
    // pass count for synced devices, and the lookup values deleting a
    // record cleared, kept until it is undeleted or purged.
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0035_recycle_bin",
        sql: r#"
CREATE INDEX records_tenant_bin_idx ON records (tenant_id, deleted_at, id)
  WHERE deleted_at IS NOT NULL;
ALTER TABLE change_counters ADD COLUMN purges INTEGER NOT NULL DEFAULT 0 CHECK (purges >= 0);
CREATE TABLE record_cleared_lookups (
  tenant_id TEXT NOT NULL,
  deleted_record_id TEXT NOT NULL,
  record_id TEXT NOT NULL,
  field_id TEXT NOT NULL,
  value TEXT NOT NULL CHECK (json_valid(value) AND length(value) <= 1024),
  cleared_version INTEGER NOT NULL CHECK (cleared_version >= 1),
  changed INTEGER NOT NULL DEFAULT 0 CHECK (changed IN (0, 1)),
  cleared_at TEXT NOT NULL,
  PRIMARY KEY (tenant_id, deleted_record_id, record_id, field_id)
);
CREATE INDEX record_cleared_lookups_record_idx
  ON record_cleared_lookups (tenant_id, record_id, field_id);
"#,
    },
    // The device's assistant marks (ADR 0034 §6): which local changes the
    // assistant bridge made, so the push that sends them says so and the
    // server re-checks them against its assistant policy. Replicas only.
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0036_replica_assistant_marks",
        sql: r#"
CREATE TABLE replica_assistant_marks (
  tenant_id TEXT NOT NULL,
  position INTEGER NOT NULL CHECK (position >= 1),
  record_id TEXT NOT NULL,
  assistant TEXT NOT NULL CHECK (assistant IN ('siri', 'gemini')),
  action_object TEXT CHECK (action_object IS NULL OR length(action_object) BETWEEN 1 AND 128),
  action_name TEXT CHECK (action_name IS NULL OR length(action_name) BETWEEN 1 AND 128),
  CHECK ((action_object IS NULL) = (action_name IS NULL)),
  PRIMARY KEY (tenant_id, position)
);
CREATE INDEX replica_assistant_marks_record_idx
  ON replica_assistant_marks (tenant_id, record_id, position);
"#,
    },
    // The path field of an object (ADR 0037 §2). Option outcomes and
    // weights (ADR 0037 §1) live in the options JSON and need no column.
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0037_object_path_field",
        sql: r#"
ALTER TABLE object_definitions ADD COLUMN path_field TEXT
  CHECK (path_field IS NULL OR length(path_field) BETWEEN 1 AND 255);
"#,
    },
    // Reports a plugin declares (ADR 0037 §5), and the ones a workspace
    // deleted, which the plugin never adds again.
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0038_plugin_reports",
        sql: r#"
ALTER TABLE reports ADD COLUMN owner_plugin TEXT
  CHECK (owner_plugin IS NULL OR length(owner_plugin) BETWEEN 1 AND 255);
ALTER TABLE reports ADD COLUMN plugin_report TEXT
  CHECK (plugin_report IS NULL OR length(plugin_report) BETWEEN 1 AND 63);
ALTER TABLE reports ADD COLUMN plugin_version INTEGER
  CHECK (plugin_version IS NULL OR plugin_version >= 1);
ALTER TABLE reports ADD COLUMN suspended INTEGER NOT NULL DEFAULT 0 CHECK (suspended IN (0, 1));
CREATE UNIQUE INDEX reports_plugin_report_idx ON reports (tenant_id, owner_plugin, plugin_report)
  WHERE owner_plugin IS NOT NULL;
CREATE TABLE plugin_report_removals (
  tenant_id TEXT NOT NULL,
  plugin_id TEXT NOT NULL CHECK (length(plugin_id) BETWEEN 1 AND 255),
  report TEXT NOT NULL CHECK (length(report) BETWEEN 1 AND 63),
  removed_at TEXT NOT NULL,
  PRIMARY KEY (tenant_id, plugin_id, report)
);
"#,
    },
    // Plugin objects kept out of service until their plugin wakes them
    // (ADR 0035 G11).
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0039_dormant_objects",
        sql: r#"
ALTER TABLE object_definitions ADD COLUMN dormant INTEGER NOT NULL DEFAULT 0 CHECK (dormant IN (0, 1));
"#,
    },
    // The fields a record name is composed from (ADR 0035 G17), as JSON.
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0040_object_name_from",
        sql: r#"
ALTER TABLE object_definitions ADD COLUMN name_from TEXT
  CHECK (name_from IS NULL OR (json_valid(name_from) AND length(name_from) <= 2000));
"#,
    },
    // Objects of an optional dependency a plugin's related-to field names,
    // waiting to join its allowlist once in service (ADR 0035 G18).
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0041_field_allowlist_offers",
        sql: r#"
CREATE TABLE field_allowlist_offers (
  tenant_id TEXT NOT NULL,
  field_id TEXT NOT NULL,
  object_api_name TEXT NOT NULL CHECK (length(object_api_name) BETWEEN 1 AND 255),
  offered_at TEXT,
  PRIMARY KEY (tenant_id, field_id, object_api_name)
);
"#,
    },
    // Field governance metadata (ADR 0035 G9), as one JSON document.
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0042_field_governance",
        sql: r#"
ALTER TABLE field_definitions ADD COLUMN governance TEXT
  CHECK (governance IS NULL OR json_type(governance) = 'object');
"#,
    },
    // Customising one object (ADR 0035 G10).
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0043_object_customise",
        sql: r#"
ALTER TABLE object_permissions ADD COLUMN customise INTEGER NOT NULL DEFAULT 0;
"#,
    },
    // Fields one plugin adds to another plugin's object (ADR 0035 G6).
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0044_extension_fields",
        sql: r#"
ALTER TABLE object_definitions ADD COLUMN resource TEXT;
CREATE UNIQUE INDEX object_definitions_resource_idx
  ON object_definitions (tenant_id, resource) WHERE resource IS NOT NULL;
ALTER TABLE field_definitions ADD COLUMN suspended INTEGER NOT NULL DEFAULT 0;
CREATE TABLE plugin_extensions (
  tenant_id TEXT NOT NULL,
  plugin_id TEXT NOT NULL,
  declarations TEXT NOT NULL CHECK (json_type(declarations) = 'array'),
  suspended INTEGER NOT NULL DEFAULT 1,
  updated_at TEXT NOT NULL,
  PRIMARY KEY (tenant_id, plugin_id)
);
"#,
    },
    // Read-only fields (ADR 0035 slice 3): values shown, never changed.
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0045_field_read_only",
        sql: r#"
ALTER TABLE field_definitions ADD COLUMN read_only INTEGER NOT NULL DEFAULT 0;
"#,
    },
    // A history kind for a change recorded without its values (ADR 0035
    // §2), rebuilt as 0031 rebuilt it.
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0046_history_updated",
        sql: r#"
CREATE TABLE record_history_next (
  tenant_id TEXT NOT NULL,
  id TEXT NOT NULL,
  record_id TEXT NOT NULL,
  object_id TEXT NOT NULL,
  kind TEXT NOT NULL CHECK (kind IN ('created', 'changed', 'updated', 'deleted', 'undeleted',
    'archived', 'unarchived')),
  field TEXT,
  old_value TEXT CHECK (old_value IS NULL OR json_valid(old_value)),
  new_value TEXT CHECK (new_value IS NULL OR json_valid(new_value)),
  changed_at TEXT NOT NULL,
  changed_by TEXT,
  correlation_id TEXT,
  source_kind TEXT CHECK (source_kind IN ('web', 'api_client', 'device', 'automation',
    'quick_action', 'assistant', 'import', 'system')),
  source_detail TEXT CHECK (source_detail IS NULL
    OR (source_kind IS NOT NULL AND length(source_detail) BETWEEN 1 AND 64)),
  PRIMARY KEY (tenant_id, id),
  CHECK ((kind = 'changed') = (field IS NOT NULL))
);
INSERT INTO record_history_next SELECT tenant_id, id, record_id, object_id, kind, field, old_value,
  new_value, changed_at, changed_by, correlation_id, source_kind, source_detail FROM record_history;
DROP TABLE record_history;
ALTER TABLE record_history_next RENAME TO record_history;
CREATE INDEX record_history_record_idx ON record_history (tenant_id, record_id, changed_at DESC, id DESC);
"#,
    },
    // Record activity (ADR 0017): one row per write, with the version it
    // left the record at, whatever the object and its fields track.
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0047_record_activity",
        sql: r#"
CREATE TABLE record_activity (
  tenant_id TEXT NOT NULL,
  id TEXT NOT NULL,
  record_id TEXT NOT NULL,
  object_id TEXT NOT NULL,
  kind TEXT NOT NULL CHECK (kind IN ('created', 'updated', 'archived', 'unarchived', 'deleted',
    'undeleted')),
  version INTEGER NOT NULL CHECK (version >= 1),
  changed_at TEXT NOT NULL,
  changed_by TEXT,
  correlation_id TEXT,
  source_kind TEXT CHECK (source_kind IN ('web', 'api_client', 'device', 'automation',
    'quick_action', 'assistant', 'import', 'system')),
  source_detail TEXT CHECK (source_detail IS NULL
    OR (source_kind IS NOT NULL AND length(source_detail) BETWEEN 1 AND 64)),
  PRIMARY KEY (tenant_id, id)
);
CREATE INDEX record_activity_record_idx ON record_activity (tenant_id, record_id, version DESC, id DESC);
"#,
    },
    // Plugin settings on fields: a JSON object the declaring plugin keeps.
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0048_field_plugin_settings",
        sql: r#"
ALTER TABLE field_definitions ADD COLUMN plugin_settings TEXT
  CHECK (plugin_settings IS NULL OR (json_valid(plugin_settings)
    AND json_type(plugin_settings) = 'object'));
"#,
    },
    // Query plans on a device (#312, #313). The details deleted with a
    // record are read in id order: with the id in the index, SQLite seeks
    // them instead of walking every record in id order to skip a sort. A
    // sort or group key joins its pivot by record and field: with the field
    // in the index, the join seeks one row instead of reading every pivot
    // of the record.
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0049_device_query_plans",
        sql: r#"
DROP INDEX records_deleted_with_idx;
CREATE INDEX records_deleted_with_idx ON records (tenant_id, deleted_with, id) WHERE deleted_with IS NOT NULL;
DROP INDEX record_index_record_idx;
CREATE INDEX record_index_record_idx ON record_index (tenant_id, record_id, field_id);
"#,
    },
    // Reports administrators add to an app's Today (ADR 0041 §5). A
    // device never serves reports, so the table stays empty there; it is
    // kept so both stores answer the same engine.
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0050_app_report_cards",
        sql: r#"
CREATE TABLE app_report_cards (
  tenant_id TEXT NOT NULL,
  app_id TEXT NOT NULL CHECK (length(app_id) BETWEEN 1 AND 200),
  report_id TEXT NOT NULL,
  position INTEGER NOT NULL CHECK (position >= 0),
  added_at TEXT NOT NULL,
  added_by TEXT,
  PRIMARY KEY (tenant_id, app_id, report_id),
  FOREIGN KEY (tenant_id, report_id) REFERENCES reports (tenant_id, id) ON DELETE CASCADE
);
CREATE INDEX app_report_cards_report_idx ON app_report_cards (tenant_id, report_id);
"#,
    },
    // Hierarchy lookups (ADR 0045 E3), fixed once the field exists.
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0051_hierarchy_lookups",
        sql: r#"
ALTER TABLE field_definitions ADD COLUMN hierarchy INTEGER NOT NULL DEFAULT 0
  CHECK (hierarchy = 0 OR (hierarchy = 1 AND field_type = 'lookup' AND reference_object_id = object_id));
"#,
    },
    // Auto-numbered record names (ADR 0045 E4): the declaration as JSON,
    // and the last number given, apart from the public-id sequence.
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0052_object_name_auto",
        sql: r#"
ALTER TABLE object_definitions ADD COLUMN name_auto TEXT
  CHECK (name_auto IS NULL OR (json_valid(name_auto) AND length(name_auto) <= 200));
ALTER TABLE object_definitions ADD COLUMN name_sequence INTEGER NOT NULL DEFAULT 0
  CHECK (name_sequence >= 0);
"#,
    },
    // Workspace settings (ADR 0045 E2): the time zone TODAY is read in.
    // No row, or no time zone, uses the system's.
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0053_workspace_settings",
        sql: r#"
CREATE TABLE workspace_settings (
  tenant_id TEXT NOT NULL PRIMARY KEY,
  time_zone TEXT CHECK (time_zone IS NULL OR length(time_zone) BETWEEN 1 AND 64),
  version INTEGER NOT NULL DEFAULT 1 CHECK (version >= 1),
  updated_at TEXT NOT NULL,
  updated_by TEXT
);
"#,
    },
    // The workspace's default theme (ADR 0047 §8): a theme id, or NULL for
    // the built-in theme.
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0054_workspace_default_theme",
        sql: r#"
ALTER TABLE workspace_settings ADD COLUMN default_theme TEXT
  CHECK (default_theme IS NULL OR length(default_theme) BETWEEN 1 AND 300);
"#,
    },
    // Fields shown for some values of a picklist (ADR 0045 E5).
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0055_field_shown_for",
        sql: r#"
ALTER TABLE field_definitions ADD COLUMN shown_for TEXT
  CHECK (shown_for IS NULL OR (json_valid(shown_for) AND json_type(shown_for) = 'object'));
"#,
    },
    // Plugin picklists that take workspace values (ADR 0045 E7).
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0056_field_extensible",
        sql: r#"
ALTER TABLE field_definitions ADD COLUMN extensible INTEGER NOT NULL DEFAULT 0
  CHECK (extensible IN (0, 1));
"#,
    },
    // The member's appearance a replica keeps (ADR 0047 §8): the server's
    // copy, or a choice made on the device that waits to be sent.
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0057_replica_appearance",
        sql: r#"
CREATE TABLE replica_appearance (
  tenant_id TEXT NOT NULL PRIMARY KEY,
  theme TEXT CHECK (theme IS NULL OR length(theme) BETWEEN 1 AND 300),
  mode TEXT NOT NULL CHECK (mode IN ('system', 'light', 'dark')),
  pending INTEGER NOT NULL CHECK (pending IN (0, 1))
);
"#,
    },
    // The fields that say when an object's records are scheduled (ADR 0041
    // §4): the start lists offer Reschedule for, and the end that moves
    // with it.
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0058_object_calendar_fields",
        sql: r#"
ALTER TABLE object_definitions ADD COLUMN calendar_start TEXT
  CHECK (calendar_start IS NULL OR length(calendar_start) BETWEEN 1 AND 255);
ALTER TABLE object_definitions ADD COLUMN calendar_end TEXT
  CHECK (calendar_end IS NULL OR (calendar_start IS NOT NULL AND length(calendar_end) BETWEEN 1 AND 255));
"#,
    },
    // Whether address lookup is on, per platform (ADR 0046 §4.3): 1 on,
    // 0 off, NULL undecided.
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0059_workspace_address_lookup",
        sql: r#"
ALTER TABLE workspace_settings ADD COLUMN address_lookup_ios INTEGER
  CHECK (address_lookup_ios IS NULL OR address_lookup_ios IN (0, 1));
ALTER TABLE workspace_settings ADD COLUMN address_lookup_android INTEGER
  CHECK (address_lookup_android IS NULL OR address_lookup_android IN (0, 1));
ALTER TABLE workspace_settings ADD COLUMN address_lookup_web INTEGER
  CHECK (address_lookup_web IS NULL OR address_lookup_web IN (0, 1));
"#,
    },
    // Each member's own arrangement of an app's Today (ADR 0048 §5): the
    // widgets in their order with their sizes, and the ones hidden, as
    // JSON the engine checks before it keeps them. Kept in the workspace's
    // file, so its backups carry it.
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0060_dashboard_layouts",
        sql: r#"
CREATE TABLE dashboard_layouts (
  tenant_id TEXT NOT NULL,
  user_id TEXT NOT NULL,
  app_id TEXT NOT NULL CHECK (length(app_id) BETWEEN 1 AND 200),
  widgets TEXT NOT NULL CHECK (json_valid(widgets) AND json_type(widgets) = 'array'),
  hidden TEXT NOT NULL CHECK (json_valid(hidden) AND json_type(hidden) = 'array'),
  updated_at TEXT NOT NULL,
  PRIMARY KEY (tenant_id, user_id, app_id)
);
"#,
    },
    // Each member's own widgets on an app's Today (ADR 0048 §5): the record
    // query the builder wrote, never its results. Kept in the workspace's
    // file, so its backups carry them.
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0061_personal_widgets",
        sql: r#"
CREATE TABLE personal_widgets (
  tenant_id TEXT NOT NULL,
  id TEXT NOT NULL,
  user_id TEXT NOT NULL,
  app_id TEXT NOT NULL CHECK (length(app_id) BETWEEN 1 AND 200),
  kind TEXT NOT NULL CHECK (kind IN ('count', 'list', 'next')),
  label TEXT NOT NULL CHECK (length(label) BETWEEN 1 AND 80),
  query TEXT NOT NULL CHECK (length(query) BETWEEN 1 AND 4000),
  fields TEXT NOT NULL CHECK (json_valid(fields) AND json_type(fields) = 'array'),
  compare TEXT CHECK (compare IS NULL OR (json_valid(compare) AND json_type(compare) = 'object')),
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  PRIMARY KEY (tenant_id, id)
);
CREATE INDEX personal_widgets_member_app
  ON personal_widgets (tenant_id, user_id, app_id, created_at);
"#,
    },
    // The standard Notes field every record has (ADR 0051 §4), up to the
    // platform's long-text limit, and the object setting that turns it
    // off without clearing what records hold.
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0062_record_notes",
        sql: r#"
ALTER TABLE records ADD COLUMN notes TEXT
  CHECK (notes IS NULL OR length(notes) BETWEEN 1 AND 32768);
ALTER TABLE object_definitions ADD COLUMN notes_enabled INTEGER NOT NULL DEFAULT 1
  CHECK (notes_enabled IN (0, 1));
"#,
    },
    // Objects whose notes were turned back on and whose records the device
    // has not finished reading again for them: kept until it has, so a
    // sync that is cut off carries on at the next one (ADR 0051 §4).
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0063_replica_notes_reloads",
        sql: r#"
CREATE TABLE replica_notes_reloads (
  tenant_id TEXT NOT NULL,
  object_id TEXT NOT NULL,
  PRIMARY KEY (tenant_id, object_id)
);
"#,
    },
    // The same marks now cover every object whose records the device has
    // still to read in full: one it newly holds, or one whose notes were
    // turned back on. Marks already kept stay.
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0064_replica_record_loads",
        sql: r#"
ALTER TABLE replica_notes_reloads RENAME TO replica_record_loads;
"#,
    },
    // Allow Add to Contacts (ADR 0052 §2): 1 on, 0 off, and off by
    // default.
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0065_workspace_contacts_export",
        sql: r#"
ALTER TABLE workspace_settings ADD COLUMN contacts_export_ios INTEGER NOT NULL DEFAULT 0
  CHECK (contacts_export_ios IN (0, 1));
"#,
    },
    // Device pins (ADR 0041 §8): the records of a plugin object a synced
    // device always keeps in full, as JSON. A replica takes it with the
    // server's definitions.
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0066_object_device_pins",
        sql: r#"
ALTER TABLE object_definitions ADD COLUMN device_pin TEXT
  CHECK (device_pin IS NULL OR (json_valid(device_pin) AND length(device_pin) <= 4096));
"#,
    },
    // Quick actions offered only while a picklist holds some values, and
    // the quick actions and validation rules a plugin's manifest declares,
    // which the plugin keeps (ADR 0032, ADR 0041 §7).
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0067_plugin_actions_and_rules",
        sql: r#"
ALTER TABLE quick_actions ADD COLUMN offered_when TEXT
  CHECK (offered_when IS NULL OR (json_valid(offered_when) AND json_type(offered_when) = 'object'));
ALTER TABLE quick_actions ADD COLUMN owner_plugin TEXT;
ALTER TABLE validation_rules ADD COLUMN owner_plugin TEXT;
"#,
    },
    // Saves to the phone's Contacts (ADR 0052 §4). A synced device keeps
    // each until a sync sends it to be audited: which record, and when, but
    // never a value. A workspace that audits them keeps each save's id, per
    // member, so a save sent again is recorded once, and its time of
    // arrival, to limit how many a member sends.
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0068_device_contacts_exports",
        sql: r#"
CREATE TABLE device_contacts_exports (
  tenant_id TEXT NOT NULL,
  user_id TEXT NOT NULL,
  id TEXT NOT NULL,
  received_at TEXT NOT NULL,
  PRIMARY KEY (tenant_id, user_id, id)
);
CREATE INDEX device_contacts_exports_member
  ON device_contacts_exports (tenant_id, user_id, received_at);
CREATE TABLE replica_device_contacts_exports (
  tenant_id TEXT NOT NULL,
  id TEXT NOT NULL,
  object TEXT NOT NULL CHECK (length(object) BETWEEN 1 AND 255),
  record TEXT NOT NULL CHECK (length(record) BETWEEN 1 AND 255),
  exported_at TEXT NOT NULL,
  PRIMARY KEY (tenant_id, id)
);
CREATE INDEX replica_device_contacts_exports_order
  ON replica_device_contacts_exports (tenant_id, exported_at, id);
"#,
    },
    // Conflicts held for the member's review (ADR 0036 slice 2, ADR 0041
    // §8): the server's copy of a record whose changes conflict with the
    // member's unpushed ones. Replica only. `remote` is emptied when the
    // record leaves the replica, so nothing of a record the member may no
    // longer read stays behind. `held_at` is when the conflict was first
    // held.
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0069_replica_conflicts",
        sql: r#"
CREATE TABLE replica_conflicts (
  tenant_id TEXT NOT NULL,
  record_id TEXT NOT NULL,
  object TEXT NOT NULL CHECK (length(object) BETWEEN 1 AND 300),
  public_id TEXT NOT NULL CHECK (length(public_id) BETWEEN 1 AND 300),
  remote TEXT CHECK (remote IS NULL OR json_valid(remote)),
  held_at TEXT NOT NULL,
  PRIMARY KEY (tenant_id, record_id)
);
CREATE INDEX replica_conflicts_tenant_held_idx ON replica_conflicts (tenant_id, held_at);
"#,
    },
    // Record drafts on the device (ADR 0036 §10): each member's unfinished
    // input to record forms, and the unsent edits kept when a record left
    // the replica (`kept`), inside the workspace's encrypted file so the
    // lease and the wipe cover them. Never record changes: no change log,
    // push queue, change feed or backup copy holds them. Times are the
    // device's, in milliseconds since the epoch.
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0070_replica_drafts",
        sql: r#"
CREATE TABLE replica_drafts (
  tenant_id TEXT NOT NULL,
  member_id TEXT NOT NULL,
  draft_id TEXT NOT NULL,
  draft_key TEXT NOT NULL,
  kind TEXT NOT NULL CHECK (kind IN ('edit', 'action', 'create', 'kept')),
  object TEXT NOT NULL,
  changed_at_ms INTEGER NOT NULL CHECK (changed_at_ms >= 0),
  revision INTEGER NOT NULL CHECK (revision >= 1),
  writer TEXT NOT NULL,
  size INTEGER NOT NULL CHECK (size >= 0),
  document TEXT NOT NULL,
  PRIMARY KEY (tenant_id, member_id, draft_id)
);
CREATE INDEX replica_drafts_key_idx ON replica_drafts (tenant_id, member_id, draft_key);
CREATE INDEX replica_drafts_changed_idx ON replica_drafts (tenant_id, member_id, changed_at_ms);
-- Counts for the member's next notice (ADR 0036 §8), with no content.
CREATE TABLE replica_draft_notices (
  tenant_id TEXT NOT NULL,
  member_id TEXT NOT NULL,
  expired INTEGER NOT NULL DEFAULT 0 CHECK (expired >= 0),
  kept INTEGER NOT NULL DEFAULT 0 CHECK (kept >= 0),
  PRIMARY KEY (tenant_id, member_id)
);
"#,
    },
    // What each of the member's changes on a device wrote, and the device's
    // trusted elapsed time as it made it (ADR 0041 §8), until it is pushed:
    // a record's steps go to the server one by one, in order, each with its
    // own values and readings. Replicas only. A replica made before takes
    // the definitions again once at its next sync, so it drops the
    // before-save automations the server no longer serves to devices.
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0071_replica_change_values",
        sql: r#"
CREATE TABLE replica_change_values (
  tenant_id TEXT NOT NULL,
  position INTEGER NOT NULL CHECK (position >= 1),
  record_id TEXT NOT NULL,
  change TEXT NOT NULL CHECK (json_valid(change)),
  PRIMARY KEY (tenant_id, position)
);
CREATE INDEX replica_change_values_record_idx
  ON replica_change_values (tenant_id, record_id, position);
UPDATE replica_sync SET metadata_version = NULL;
"#,
    },
    // The message a quick action prepares for the member to send from
    // their own phone (ADR 0041 §9): who it is to, the plugin's starting
    // templates and the workspace's own text, as JSON. The table already
    // carries tenant_id.
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0073_quick_action_messages",
        sql: r#"
ALTER TABLE quick_actions ADD COLUMN message TEXT
  CHECK (message IS NULL OR (json_valid(message) AND json_type(message) = 'object'
         AND length(message) <= 65536));
"#,
    },
    // An update action that applies only its presets and asks for nothing,
    // such as a one-press status change (ADR 0041 §7).
    TenantMigration {
        owner: ENGINE_CONTEXT,
        id: "0074_quick_actions_presets_only",
        sql: r#"
-- An update action may apply only its presets and ask for nothing, and a
-- plugin's action may always ask for a second press (confirm). SQLite cannot
-- change a column's check, so the table is made again, keeping each action's
-- message (0073).
CREATE TABLE quick_actions_next (
  tenant_id TEXT NOT NULL,
  id TEXT NOT NULL,
  object_id TEXT NOT NULL,
  name TEXT NOT NULL CHECK (length(name) BETWEEN 1 AND 63),
  label TEXT NOT NULL CHECK (length(label) BETWEEN 1 AND 80),
  kind TEXT NOT NULL CHECK (kind IN ('update', 'create')),
  position INTEGER NOT NULL CHECK (position >= 0),
  target_object_id TEXT,
  target_field TEXT,
  fields TEXT NOT NULL CHECK (json_valid(fields) AND json_type(fields) = 'array'
    AND json_array_length(fields) BETWEEN 0 AND 20),
  presets TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(presets) AND json_type(presets) = 'object'),
  version INTEGER NOT NULL DEFAULT 1 CHECK (version >= 1),
  created_at TEXT NOT NULL,
  created_by TEXT,
  updated_at TEXT NOT NULL,
  updated_by TEXT,
  offered_when TEXT
    CHECK (offered_when IS NULL OR (json_valid(offered_when) AND json_type(offered_when) = 'object')),
  owner_plugin TEXT,
  message TEXT
    CHECK (message IS NULL OR (json_valid(message) AND json_type(message) = 'object'
           AND length(message) <= 65536)),
  confirm INTEGER NOT NULL DEFAULT 0 CHECK (confirm IN (0, 1)),
  CHECK ((kind = 'create') = (target_object_id IS NOT NULL AND target_field IS NOT NULL)),
  CHECK ((target_object_id IS NULL) = (target_field IS NULL)),
  CHECK (json_array_length(fields) >= 1 OR (kind = 'update' AND presets <> '{}')),
  PRIMARY KEY (tenant_id, id),
  UNIQUE (tenant_id, object_id, name)
);
INSERT INTO quick_actions_next (tenant_id, id, object_id, name, label, kind, position,
  target_object_id, target_field, fields, presets, version, created_at, created_by,
  updated_at, updated_by, offered_when, owner_plugin, message)
SELECT tenant_id, id, object_id, name, label, kind, position, target_object_id,
  target_field, fields, presets, version, created_at, created_by, updated_at, updated_by,
  offered_when, owner_plugin, message
FROM quick_actions;
DROP TABLE quick_actions;
ALTER TABLE quick_actions_next RENAME TO quick_actions;
CREATE INDEX quick_actions_target_idx ON quick_actions (tenant_id, target_object_id)
  WHERE target_object_id IS NOT NULL;
"#,
    },
];

/// Tables a backup copy of a workspace's file never holds (ADR 0036 §10):
/// the member's drafts are not workspace data, so a copy is made without
/// them ([`SqliteTenantDatabases::clearing_in_copies`]).
pub const COPY_CLEARED_TABLES: &[&str] = &["replica_drafts", "replica_draft_notices"];

/// The table that keeps files' keys, so that a backup copy knows whether the
/// workspace holds any ([`SqliteTenantDatabases::with_file_keys_in`]).
pub const FILE_KEYS_TABLE: &str = "record_files";

/// Erases files of workspace `?1`, to be narrowed: the key goes, and what
/// it says the file held. The row stays, as a marker.
const ERASE: &str = "UPDATE record_files SET sealing_key = NULL, sha256 = NULL, \
     reference = NULL \
     WHERE tenant_id = ?1 AND sealing_key IS NOT NULL";

/// The files that wait to be erased in workspace `?1` since before `?2`:
/// those a record stopped holding, and those of a deleted field or object.
/// Left alone are the ones a turned-off plugin hides, and those of a record
/// in `held` ([`HELD`], which goes before it). Each half finds its files by an
/// index of its own; `CROSS JOIN` keeps SQLite from starting with the files.
/// Erasing them and telling the member of them both read this, so that
/// nothing goes that was not told.
const WAITING_FILES: &str = "\
     SELECT h.id FROM record_files h \
     LEFT JOIN field_definitions f ON f.tenant_id = h.tenant_id AND f.id = h.field_id \
     LEFT JOIN object_definitions o ON o.tenant_id = f.tenant_id AND o.id = f.object_id \
     WHERE h.tenant_id = ?1 AND h.sealing_key IS NOT NULL AND h.removed_at < ?2 \
       AND coalesce(f.suspended, 0) = 0 AND coalesce(o.suspended, 0) = 0 \
       AND h.record_id NOT IN (SELECT id FROM held) \
     UNION \
     SELECT h.id FROM field_definitions f \
     LEFT JOIN object_definitions o ON o.tenant_id = f.tenant_id AND o.id = f.object_id \
     CROSS JOIN record_files h ON h.tenant_id = f.tenant_id AND h.field_id = f.id \
     WHERE f.tenant_id = ?1 AND h.sealing_key IS NOT NULL \
       AND (f.deleted_at < ?2 OR o.deleted_at < ?2) \
       AND f.suspended = 0 AND coalesce(o.suspended, 0) = 0 \
       AND h.record_id NOT IN (SELECT id FROM held)";

/// After every time the store writes.
const NO_LIMIT: &str = "9999-12-31T23:59:59.999999Z";

/// [`ObjectTx::erase_removed_files`]: workspace `?1`, before `?2`, at most
/// `?3`.
pub(crate) fn erase_removed_sql() -> String {
    format!(
        "{HELD} UPDATE record_files SET sealing_key = NULL, sha256 = NULL, reference = NULL \
         WHERE tenant_id = ?1 AND sealing_key IS NOT NULL \
           AND id IN ({WAITING_FILES} ORDER BY 1 LIMIT ?3) RETURNING id"
    )
}

/// [`ObjectTx::waiting_files`]: workspace `?1`, before `?2`.
pub(crate) fn waiting_files_sql() -> String {
    format!(
        "{HELD}, waiting (id) AS MATERIALIZED ({WAITING_FILES}) \
         SELECT b.api_name, b.plural_label, count(*) AS files \
         FROM waiting w \
         CROSS JOIN record_files h ON h.tenant_id = ?1 AND h.id = w.id \
         CROSS JOIN records r ON r.tenant_id = ?1 AND r.id = h.record_id \
         CROSS JOIN object_definitions b ON b.tenant_id = ?1 AND b.id = r.object_id \
         GROUP BY b.id, b.api_name, b.plural_label ORDER BY b.plural_label, b.api_name"
    )
}

fn ids_json(ids: &[Uuid]) -> Result<String, ObjectError> {
    serde_json::to_string(ids).map_err(|_| ObjectError::Invariant)
}

/// Tables a restored backup starts without ([`SqliteTenantDatabases::clearing_in_restored`]):
/// the removal date belongs to the member who was told on the device the
/// backup was made on, so a restored workspace tells them again before
/// anything is removed (ADR 0055 §5).
pub const RESTORE_CLEARED_TABLES: &[&str] = &["recycle_bin_removal"];

/// [`ObjectTx::held_in_bin`] for workspace `?1`, as `held`. Every step from a
/// record to those it is tied to looks up one end in an index:
/// `record_references_record_idx` or `record_references_target_idx`.
const HELD: &str = "\
     WITH RECURSIVE hiding (id) AS MATERIALIZED ( \
       SELECT id FROM object_definitions WHERE tenant_id = ?1 AND suspended), \
     hidden_ties (id) AS MATERIALIZED ( \
       SELECT id FROM field_definitions WHERE tenant_id = ?1 AND field_type = 'master_detail' \
         AND (object_id IN (SELECT id FROM hiding) \
           OR reference_object_id IN (SELECT id FROM hiding))), \
     held (id) AS ( \
       SELECT id FROM records WHERE tenant_id = ?1 AND deleted_at IS NOT NULL \
         AND EXISTS (SELECT 1 FROM hiding) \
         AND (object_id IN (SELECT id FROM hiding) \
           OR EXISTS (SELECT 1 FROM record_references l WHERE l.tenant_id = ?1 \
             AND l.record_id = records.id AND l.field_id IN (SELECT id FROM hidden_ties)) \
           OR EXISTS (SELECT 1 FROM record_references l WHERE l.tenant_id = ?1 \
             AND l.target_id = records.id AND l.field_id IN (SELECT id FROM hidden_ties))) \
       UNION \
       SELECT n.id FROM held h \
       CROSS JOIN record_references l ON l.tenant_id = ?1 AND l.record_id = h.id \
       CROSS JOIN field_definitions f ON f.tenant_id = ?1 AND f.id = l.field_id \
         AND f.field_type = 'master_detail' \
       CROSS JOIN records n ON n.tenant_id = ?1 AND n.id = l.target_id AND n.deleted_at IS NOT NULL \
       UNION \
       SELECT n.id FROM held h \
       CROSS JOIN record_references l ON l.tenant_id = ?1 AND l.target_id = h.id \
       CROSS JOIN field_definitions f ON f.tenant_id = ?1 AND f.id = l.field_id \
         AND f.field_type = 'master_detail' \
       CROSS JOIN records n ON n.tenant_id = ?1 AND n.id = l.record_id AND n.deleted_at IS NOT NULL)";

/// The recycle bin's reads that follow ties between records, for the tests
/// of how SQLite runs them.
#[doc(hidden)]
pub fn recycle_bin_reads() -> [String; 3] {
    [held_in_bin_sql(), removal_bins_sql(), BIN_TIES.to_owned()]
}

fn held_in_bin_sql() -> String {
    format!("{HELD} SELECT id FROM held")
}

fn removal_bins_sql() -> String {
    format!(
        "{HELD} SELECT b.api_name, b.plural_label, b.status = 'active' AS restorable, \
           count(*) AS records \
         FROM records r JOIN object_definitions b \
           ON b.tenant_id = r.tenant_id AND b.id = r.object_id \
         WHERE r.tenant_id = ?1 AND r.deleted_at IS NOT NULL \
           AND (?2 IS NULL OR r.deleted_at < ?2) \
           AND r.id NOT IN (SELECT id FROM held) \
         GROUP BY b.id, b.api_name, b.plural_label, b.status ORDER BY b.plural_label, b.api_name"
    )
}

/// [`ObjectTx::bin_ties`] for the ids in the JSON array `?2`.
const BIN_TIES: &str = "\
     WITH wanted (id) AS MATERIALIZED (SELECT value FROM json_each(?2)) \
     SELECT r.id AS record, NULL AS other, 1 AS hidden \
     FROM wanted w \
     CROSS JOIN records r ON r.tenant_id = ?1 AND r.id = w.id \
     CROSS JOIN object_definitions o ON o.tenant_id = ?1 AND o.id = r.object_id AND o.suspended \
     UNION ALL \
     SELECT w.id, CASE WHEN n.deleted_at IS NOT NULL THEN n.id END, o.suspended \
     FROM wanted w \
     CROSS JOIN record_references l ON l.tenant_id = ?1 AND l.record_id = w.id \
     CROSS JOIN field_definitions f ON f.tenant_id = ?1 AND f.id = l.field_id \
       AND f.field_type = 'master_detail' \
     CROSS JOIN records n ON n.tenant_id = ?1 AND n.id = l.target_id \
     CROSS JOIN object_definitions o ON o.tenant_id = ?1 AND o.id = n.object_id \
     WHERE n.deleted_at IS NOT NULL OR o.suspended \
     UNION ALL \
     SELECT w.id, CASE WHEN n.deleted_at IS NOT NULL THEN n.id END, o.suspended \
     FROM wanted w \
     CROSS JOIN record_references l ON l.tenant_id = ?1 AND l.target_id = w.id \
     CROSS JOIN field_definitions f ON f.tenant_id = ?1 AND f.id = l.field_id \
       AND f.field_type = 'master_detail' \
     CROSS JOIN records n ON n.tenant_id = ?1 AND n.id = l.record_id \
     CROSS JOIN object_definitions o ON o.tenant_id = ?1 AND o.id = n.object_id \
     WHERE n.deleted_at IS NOT NULL OR o.suspended";

/// [`ObjectTx::bin_details`] for the ids in the JSON array `?2`.
const BIN_DETAILS: &str = "\
     WITH wanted (id) AS MATERIALIZED (SELECT value FROM json_each(?2)) \
     SELECT d.id AS detail, m.id AS master, m.deleted_at \
     FROM wanted w \
     CROSS JOIN records d ON d.tenant_id = ?1 AND d.id = w.id AND d.deleted_at IS NOT NULL \
     CROSS JOIN record_references l ON l.tenant_id = ?1 AND l.record_id = d.id \
     CROSS JOIN field_definitions f ON f.tenant_id = ?1 AND f.id = l.field_id \
       AND f.field_type = 'master_detail' \
     CROSS JOIN records m ON m.tenant_id = ?1 AND m.id = l.target_id AND m.deleted_at IS NOT NULL \
     UNION \
     SELECT d.id, m.id, m.deleted_at \
     FROM wanted w \
     CROSS JOIN records m ON m.tenant_id = ?1 AND m.id = w.id AND m.deleted_at IS NOT NULL \
     CROSS JOIN record_references l ON l.tenant_id = ?1 AND l.target_id = m.id \
     CROSS JOIN field_definitions f ON f.tenant_id = ?1 AND f.id = l.field_id \
       AND f.field_type = 'master_detail' \
     CROSS JOIN records d ON d.tenant_id = ?1 AND d.id = l.record_id AND d.deleted_at IS NOT NULL";

/// [`ObjectTx::bin_contents`] of workspace `?1` before `?2`.
fn bin_contents_sql() -> String {
    format!(
        "{HELD} \
           SELECT r.id, r.version, r.id IN (SELECT id FROM held), o.status = 'active', \
             r.deleted_with IS NOT NULL AND EXISTS (SELECT 1 FROM records m \
               JOIN object_definitions mo ON mo.tenant_id = ?1 AND mo.id = m.object_id \
                 AND mo.status = 'active' \
               WHERE m.tenant_id = ?1 AND m.id = r.deleted_with AND m.deleted_at IS NOT NULL) \
           FROM records r JOIN object_definitions o ON o.tenant_id = ?1 AND o.id = r.object_id \
           WHERE r.tenant_id = ?1 AND r.deleted_at IS NOT NULL AND r.deleted_at < ?2"
    )
}

/// The reads of deleting for good, for the tests of how SQLite runs them.
#[doc(hidden)]
pub fn bin_removal_reads() -> [String; 2] {
    [bin_contents_sql(), BIN_DETAILS.to_owned()]
}

fn id_from(text: &str) -> Result<Uuid, ObjectError> {
    Uuid::parse_str(text).map_err(|_| ObjectError::Invariant)
}

#[derive(Clone)]
pub struct SqliteObjectStore {
    databases: Arc<SqliteTenantDatabases>,
}

impl SqliteObjectStore {
    /// `databases` must have been created with [`SQLITE_MIGRATIONS`].
    pub fn new(databases: Arc<SqliteTenantDatabases>) -> Self {
        Self { databases }
    }
}

fn local_draft_row(row: &SqliteRow) -> Result<crate::LocalDraft, ObjectError> {
    let id: String = row.try_get("draft_id")?;
    let document: String = row.try_get("document")?;
    Ok(crate::LocalDraft {
        id: Uuid::parse_str(&id).map_err(|_| ObjectError::Invariant)?,
        key: row.try_get("draft_key")?,
        kind: row.try_get("kind")?,
        object: row.try_get("object")?,
        changed_at: row.try_get("changed_at_ms")?,
        revision: row.try_get("revision")?,
        writer: row.try_get("writer")?,
        size: row.try_get("size")?,
        document: serde_json::from_str(&document).map_err(|_| ObjectError::Invariant)?,
    })
}

fn storage(error: SqliteStoreError) -> ObjectError {
    match error {
        SqliteStoreError::Database(error) => ObjectError::Database(error),
        SqliteStoreError::MigrationDrift { .. } => ObjectError::Invariant,
        // The device keystore is locked or holds another key: the replica
        // cannot be opened until it unlocks (ADR 0024, "Encryption at rest").
        SqliteStoreError::Key => ObjectError::Conflict("storage.key_unavailable"),
        // A workspace whose file is gone, opened only if it exists.
        SqliteStoreError::Missing => ObjectError::Conflict("storage.workspace_missing"),
        // Closed while the device is locked (ADR 0024, "On the phone").
        SqliteStoreError::Suspended => ObjectError::Conflict("storage.workspace_locked"),
        SqliteStoreError::Io(error) => ObjectError::Database(sqlx::Error::Io(error)),
        // Only copying a workspace's file for a backup gives these, never
        // a store's own reads and writes.
        SqliteStoreError::NotACopy
        | SqliteStoreError::NewerCopy
        | SqliteStoreError::Exists
        | SqliteStoreError::NotATableName(_)
        | SqliteStoreError::NotUnicodePath
        | SqliteStoreError::NotAFilePath
        | SqliteStoreError::CopyNotCompact
        | SqliteStoreError::FilesNotCopied => ObjectError::Invariant,
    }
}

#[async_trait]
impl ObjectStore for SqliteObjectStore {
    async fn begin(&self, tenant_id: Uuid) -> Result<Box<dyn ObjectTx>, ObjectError> {
        let tx = self.databases.begin(tenant_id).await.map_err(storage)?;
        Ok(Box::new(SqliteObjectTx {
            tx,
            tenant: tenant_id.to_string(),
            tenant_id,
            files: self.databases.files().clone(),
            erased: Vec::new(),
            erased_at_savepoint: 0,
            spoken: Spoken::Source,
        }))
    }

    async fn begin_read(&self, tenant_id: Uuid) -> Result<Box<dyn ObjectTx>, ObjectError> {
        let tx = self
            .databases
            .begin_read(tenant_id)
            .await
            .map_err(storage)?;
        Ok(Box::new(SqliteObjectTx {
            tx,
            tenant: tenant_id.to_string(),
            tenant_id,
            files: self.databases.files().clone(),
            erased: Vec::new(),
            erased_at_savepoint: 0,
            spoken: Spoken::Source,
        }))
    }
}

struct SqliteObjectTx {
    tx: Transaction<'static, Sqlite>,
    tenant: String,
    tenant_id: Uuid,
    files: DiskFiles,
    /// Files whose keys this transaction removed, deleted once it commits.
    erased: Vec<Uuid>,
    /// How many of them were erased before the savepoint.
    erased_at_savepoint: usize,
    /// The language labels are given in.
    spoken: Spoken,
}

const TRANSLATION_COLUMNS: &str =
    "kind, target, key, language, plugin_id, plugin_version, source_text, text";

fn translation_from_row(row: &SqliteRow) -> Result<MetadataTranslation, ObjectError> {
    Ok(MetadataTranslation {
        kind: row.try_get("kind")?,
        target: row.try_get("target")?,
        key: row.try_get("key")?,
        language: row.try_get("language")?,
        plugin_id: row.try_get("plugin_id")?,
        plugin_version: row.try_get("plugin_version")?,
        source_text: row.try_get("source_text")?,
        text: row.try_get("text")?,
    })
}

impl SqliteObjectTx {
    /// The labels in the language this transaction speaks, read once; `None`
    /// while it gives them as they are stored.
    async fn labels(&mut self) -> Result<Option<Arc<LabelBook>>, ObjectError> {
        let language = match &self.spoken {
            Spoken::Source => return Ok(None),
            Spoken::Read(book) => return Ok(Some(book.clone())),
            Spoken::Language(language) => *language,
        };
        let mut rows = Vec::new();
        for tag in language.chain() {
            let found = sqlx::query(&format!(
                "SELECT {TRANSLATION_COLUMNS} FROM metadata_translations \
                 WHERE tenant_id = ?1 AND language = ?2 AND source = 'plugin'"
            ))
            .bind(&self.tenant)
            .bind(*tag)
            .fetch_all(&mut *self.tx)
            .await?;
            for row in &found {
                rows.push(translation_from_row(row)?);
            }
        }
        let mut objects = HashMap::new();
        if !rows.is_empty() {
            for row in
                &sqlx::query("SELECT id, api_name FROM object_definitions WHERE tenant_id = ?1")
                    .bind(&self.tenant)
                    .fetch_all(&mut *self.tx)
                    .await?
            {
                objects.insert(uuid(row, "id")?, row.try_get("api_name")?);
            }
        }
        let book = Arc::new(LabelBook::new(language, rows, objects));
        self.spoken = Spoken::Read(book.clone());
        Ok(Some(book))
    }

    /// `definitions` with their labels in the language spoken.
    async fn spoken<T>(
        &mut self,
        mut definitions: Vec<T>,
        say: fn(&LabelBook, &mut T),
    ) -> Result<Vec<T>, ObjectError> {
        if let Some(book) = Box::pin(self.labels()).await? {
            for definition in &mut definitions {
                say(&book, definition);
            }
        }
        Ok(definitions)
    }

    /// Keeps the ids an erasing statement returned, for after the commit.
    fn erase_after_commit(&mut self, ids: Vec<String>) -> Result<u64, ObjectError> {
        let count = ids.len() as u64;
        for id in ids {
            self.erased
                .push(Uuid::parse_str(&id).map_err(|_| ObjectError::Invariant)?);
        }
        Ok(count)
    }

    /// Replaces a related-to field's allowlist rows with its current list;
    /// other fields keep none.
    async fn write_reference_objects(
        &mut self,
        field: &FieldDefinition,
    ) -> Result<(), ObjectError> {
        if field.field_type != FieldType::RelatedTo {
            return Ok(());
        }
        sqlx::query("DELETE FROM field_reference_objects WHERE tenant_id = ?1 AND field_id = ?2")
            .bind(&self.tenant)
            .bind(field.id.to_string())
            .execute(&mut *self.tx)
            .await?;
        for (position, object_id) in field.reference_object_ids.iter().enumerate() {
            sqlx::query(
                "INSERT INTO field_reference_objects (tenant_id, field_id, object_id, position) \
                 VALUES (?1, ?2, ?3, ?4)",
            )
            .bind(&self.tenant)
            .bind(field.id.to_string())
            .bind(object_id.to_string())
            .bind(i64::try_from(position).map_err(|_| ObjectError::Invariant)?)
            .execute(&mut *self.tx)
            .await?;
        }
        Ok(())
    }

    /// Runs a rendered query. UUIDs and times are stored as text.
    async fn run_query(&mut self, rendered: &Rendered) -> Result<Vec<SqliteRow>, ObjectError> {
        let mut query = sqlx::query(&rendered.sql);
        for param in &rendered.params {
            query = match param {
                Param::Text(text) => query.bind(text.clone()),
                Param::Number(number) => query.bind(*number),
                Param::Int(number) => query.bind(*number),
                Param::Time(time) => query.bind(timestamp(*time)),
                Param::Uuid(id) => query.bind(id.to_string()),
            };
        }
        Ok(query.fetch_all(&mut *self.tx).await?)
    }
}

/// An object's composed name (ADR 0035 G17), stored as JSON text.
fn shown_for(value: Option<String>) -> Result<Option<crate::ShownFor>, ObjectError> {
    value
        .map(|value| serde_json::from_str(&value).map_err(|_| ObjectError::Invariant))
        .transpose()
}

fn shown_for_json(field: &FieldDefinition) -> Option<String> {
    field
        .shown_for
        .as_ref()
        .and_then(|shown_for| serde_json::to_string(shown_for).ok())
}

fn name_from(value: Option<String>) -> Result<Option<crate::NameFrom>, ObjectError> {
    value
        .map(|value| serde_json::from_str(&value).map_err(|_| ObjectError::Invariant))
        .transpose()
}

fn name_from_json(object: &ObjectDefinition) -> Option<String> {
    object
        .name_from
        .as_ref()
        .and_then(|name_from| serde_json::to_string(name_from).ok())
}

/// An object's auto-numbered name (ADR 0045 E4), stored as JSON text.
fn name_auto(value: Option<String>) -> Result<Option<crate::NameAuto>, ObjectError> {
    value
        .map(|value| serde_json::from_str(&value).map_err(|_| ObjectError::Invariant))
        .transpose()
}

/// An object's device pin (ADR 0041 §8), stored as JSON text.
fn device_pin(value: Option<String>) -> Result<Option<crate::DevicePin>, ObjectError> {
    value
        .map(|value| serde_json::from_str(&value).map_err(|_| ObjectError::Invariant))
        .transpose()
}

fn device_pin_json(object: &ObjectDefinition) -> Option<String> {
    object
        .device_pin
        .as_ref()
        .and_then(|pin| serde_json::to_string(pin).ok())
}

fn name_auto_json(object: &ObjectDefinition) -> Option<String> {
    object
        .name_auto
        .as_ref()
        .and_then(|name_auto| serde_json::to_string(name_auto).ok())
}

const OBJECT_COLUMNS: &str =
    "id, api_name, label, plural_label, description, origin, owner_plugin, \
     key_prefix, name_label, sharing_model, searchable, in_navigation, status, version, \
     created_at, created_by, updated_at, updated_by, grant_hierarchy, track_history, suspended, \
     path_field, dormant, name_from, resource, name_auto, calendar_start, calendar_end, notes_enabled, device_pin";
const FIELD_COLUMNS: &str = "f.id, f.object_id, f.api_name, f.label, f.description, f.field_type, \
     f.origin, f.required, f.unique_value, f.indexed, f.searchable, f.max_length, f.scale, \
     f.options, f.default_value, f.reference_object_id, r.api_name AS reference_api, \
     f.delete_behaviour, f.hierarchy, f.shown_for, f.extensible, f.position, f.status, f.version, f.created_at, f.created_by, \
     f.updated_at, f.updated_by, f.track_history, f.formula, f.formula_type, f.lookup_filter, f.read_permission, f.write_permission, f.governance, f.read_only, f.plugin_settings, \
     f.rollup_function, f.rollup_relationship_id, f.rollup_field_id, \
     ro.api_name AS rollup_object, rr.api_name AS rollup_relationship, rf.api_name AS rollup_field, \
     (SELECT json_group_array(json_array(a.object_id, a.api_name)) FROM ( \
        SELECT fa.object_id, oa.api_name FROM field_reference_objects fa \
        JOIN object_definitions oa ON oa.tenant_id = fa.tenant_id AND oa.id = fa.object_id \
        WHERE fa.tenant_id = f.tenant_id AND fa.field_id = f.id ORDER BY fa.position) a) \
       AS reference_objects";
const FIELD_FROM: &str = "FROM field_definitions f LEFT JOIN object_definitions r \
     ON r.tenant_id = f.tenant_id AND r.id = f.reference_object_id \
     LEFT JOIN field_definitions rr ON rr.tenant_id = f.tenant_id AND rr.id = f.rollup_relationship_id \
     LEFT JOIN object_definitions ro ON ro.tenant_id = rr.tenant_id AND ro.id = rr.object_id \
     LEFT JOIN field_definitions rf ON rf.tenant_id = f.tenant_id AND rf.id = f.rollup_field_id";
const RECORD_COLUMNS: &str =
    "r.id, r.object_id, r.public_id, r.name, r.owner_id, r.record_type_id, \
     r.data, r.version, r.created_at, r.created_by, r.updated_at, r.updated_by, r.touched_at, \
     r.archived_at, r.deleted_at, r.notes, r.deleted_by";

fn parse<T>(value: Option<T>) -> Result<T, ObjectError> {
    value.ok_or(ObjectError::Invariant)
}

fn uuid(row: &SqliteRow, column: &str) -> Result<Uuid, ObjectError> {
    Uuid::parse_str(&row.try_get::<String, _>(column)?).map_err(|_| ObjectError::Invariant)
}

fn optional_uuid(row: &SqliteRow, column: &str) -> Result<Option<Uuid>, ObjectError> {
    row.try_get::<Option<String>, _>(column)?
        .map(|value| Uuid::parse_str(&value).map_err(|_| ObjectError::Invariant))
        .transpose()
}

fn time(row: &SqliteRow, column: &str) -> Result<DateTime<Utc>, ObjectError> {
    parse(parse_timestamp(&row.try_get::<String, _>(column)?))
}

fn optional_time(row: &SqliteRow, column: &str) -> Result<Option<DateTime<Utc>>, ObjectError> {
    row.try_get::<Option<String>, _>(column)?
        .map(|value| parse(parse_timestamp(&value)))
        .transpose()
}

fn flag(row: &SqliteRow, column: &str) -> Result<bool, ObjectError> {
    Ok(row.try_get::<i64, _>(column)? != 0)
}

fn encode<T: serde::Serialize>(value: &T) -> Result<String, ObjectError> {
    serde_json::to_string(value).map_err(|_| ObjectError::Invariant)
}

fn text(id: Option<Uuid>) -> Option<String> {
    id.map(|id| id.to_string())
}

fn conflict_on_unique(error: sqlx::Error, code: &'static str) -> ObjectError {
    if ObjectError::is_unique_violation(&error) {
        ObjectError::Conflict(code)
    } else {
        ObjectError::Database(error)
    }
}

fn object_from_row(row: &SqliteRow) -> Result<ObjectDefinition, ObjectError> {
    Ok(ObjectDefinition {
        id: uuid(row, "id")?,
        api_name: row.try_get("api_name")?,
        label: row.try_get("label")?,
        plural_label: row.try_get("plural_label")?,
        description: row.try_get("description")?,
        origin: parse(Origin::parse(&row.try_get::<String, _>("origin")?))?,
        owner_plugin: row.try_get("owner_plugin")?,
        key_prefix: row.try_get("key_prefix")?,
        name_label: row.try_get("name_label")?,
        sharing_model: parse(SharingModel::parse(
            &row.try_get::<String, _>("sharing_model")?,
        ))?,
        grant_hierarchy: flag(row, "grant_hierarchy")?,
        track_history: flag(row, "track_history")?,
        searchable: flag(row, "searchable")?,
        in_navigation: flag(row, "in_navigation")?,
        path_field: row.try_get("path_field")?,
        calendar_start: row.try_get("calendar_start")?,
        calendar_end: row.try_get("calendar_end")?,
        notes_enabled: flag(row, "notes_enabled")?,
        name_from: name_from(row.try_get("name_from")?)?,
        name_auto: name_auto(row.try_get("name_auto")?)?,
        device_pin: device_pin(row.try_get("device_pin")?)?,
        dormant: flag(row, "dormant")?,
        resource: row.try_get("resource")?,
        suspended_fields: Default::default(),
        status: parse(DefinitionStatus::parse(
            &row.try_get::<String, _>("status")?,
        ))?,
        suspended: flag(row, "suspended")?,
        version: row.try_get("version")?,
        created_at: time(row, "created_at")?,
        created_by: optional_uuid(row, "created_by")?,
        updated_at: time(row, "updated_at")?,
        updated_by: optional_uuid(row, "updated_by")?,
        fields: Vec::new(),
    })
}

const REPORT_COLUMNS: &str = "id, name, description, query, chart, label_column, value_column, \
     visibility, owner_id, version, created_at, created_by, updated_at, updated_by, \
     owner_plugin, plugin_report, plugin_version, suspended";

fn report_from_row(row: &SqliteRow) -> Result<crate::Report, ObjectError> {
    Ok(crate::Report {
        id: uuid(row, "id")?,
        name: row.try_get("name")?,
        description: row.try_get("description")?,
        query: row.try_get("query")?,
        chart: parse(crate::ReportChart::parse(
            &row.try_get::<String, _>("chart")?,
        ))?,
        label_column: row.try_get("label_column")?,
        value_column: row.try_get("value_column")?,
        visibility: parse(crate::ReportVisibility::parse(
            &row.try_get::<String, _>("visibility")?,
        ))?,
        owner_id: uuid(row, "owner_id")?,
        version: row.try_get("version")?,
        created_at: time(row, "created_at")?,
        created_by: optional_uuid(row, "created_by")?,
        updated_at: time(row, "updated_at")?,
        updated_by: optional_uuid(row, "updated_by")?,
        owner_plugin: row.try_get("owner_plugin")?,
        plugin_report: row.try_get("plugin_report")?,
        plugin_version: row.try_get("plugin_version")?,
        suspended: flag(row, "suspended")?,
    })
}

/// A field's governance declarations as stored: NULL when it has none.
fn governance_column(governance: &crate::FieldGovernance) -> Result<Option<String>, ObjectError> {
    if governance.is_empty() {
        return Ok(None);
    }
    encode(governance).map(Some)
}

fn field_from_row(row: &SqliteRow) -> Result<FieldDefinition, ObjectError> {
    let governance = match row.try_get::<Option<String>, _>("governance")? {
        Some(stored) => serde_json::from_str(&stored).map_err(|_| ObjectError::Invariant)?,
        None => crate::FieldGovernance::default(),
    };
    let options: Vec<PicklistOption> = serde_json::from_str(&row.try_get::<String, _>("options")?)
        .map_err(|_| ObjectError::Invariant)?;
    let default_value = row
        .try_get::<Option<String>, _>("default_value")?
        .map(|value| serde_json::from_str::<Value>(&value).map_err(|_| ObjectError::Invariant))
        .transpose()?;
    let delete_behaviour: Option<String> = row.try_get("delete_behaviour")?;
    let (reference_object_ids, reference_objects) = super::reference_objects(
        &serde_json::from_str::<Value>(&row.try_get::<String, _>("reference_objects")?)
            .map_err(|_| ObjectError::Invariant)?,
    )?;
    Ok(FieldDefinition {
        id: uuid(row, "id")?,
        object_id: uuid(row, "object_id")?,
        api_name: row.try_get("api_name")?,
        label: row.try_get("label")?,
        description: row.try_get("description")?,
        field_type: parse(FieldType::parse(&row.try_get::<String, _>("field_type")?))?,
        origin: parse(Origin::parse(&row.try_get::<String, _>("origin")?))?,
        required: flag(row, "required")?,
        unique: flag(row, "unique_value")?,
        indexed: flag(row, "indexed")?,
        searchable: flag(row, "searchable")?,
        track_history: flag(row, "track_history")?,
        max_length: row.try_get("max_length")?,
        scale: row.try_get("scale")?,
        options,
        default_value,
        reference_object_id: optional_uuid(row, "reference_object_id")?,
        reference_object: row.try_get("reference_api")?,
        reference_object_ids,
        reference_objects,
        delete_behaviour: delete_behaviour
            .map(|value| parse(DeleteBehaviour::parse(&value)))
            .transpose()?,
        hierarchy: flag(row, "hierarchy")?,
        shown_for: shown_for(row.try_get("shown_for")?)?,
        extensible: row.try_get("extensible")?,
        lookup_filter: row.try_get("lookup_filter")?,
        read_permission: row.try_get("read_permission")?,
        write_permission: row.try_get("write_permission")?,
        governance,
        read_only: row.try_get("read_only")?,
        formula: row.try_get("formula")?,
        formula_type: row
            .try_get::<Option<String>, _>("formula_type")?
            .map(|value| parse(FieldType::parse(&value)))
            .transpose()?,
        rollup: match row.try_get::<Option<String>, _>("rollup_function")? {
            Some(function) => Some(Rollup {
                function: parse(RollupFunction::parse(&function))?,
                relationship_id: parse(optional_uuid(row, "rollup_relationship_id")?)?,
                field_id: optional_uuid(row, "rollup_field_id")?,
                object: parse(row.try_get("rollup_object")?)?,
                relationship: parse(row.try_get("rollup_relationship")?)?,
                field: row.try_get("rollup_field")?,
            }),
            None => None,
        },
        position: row.try_get("position")?,
        status: parse(DefinitionStatus::parse(
            &row.try_get::<String, _>("status")?,
        ))?,
        version: row.try_get("version")?,
        created_at: time(row, "created_at")?,
        created_by: optional_uuid(row, "created_by")?,
        updated_at: time(row, "updated_at")?,
        updated_by: optional_uuid(row, "updated_by")?,
        plugin_settings: row
            .try_get::<Option<String>, _>("plugin_settings")?
            .map(|stored| serde_json::from_str(&stored).map_err(|_| ObjectError::Invariant))
            .transpose()?,
    })
}

const RULE_COLUMNS: &str = "id, object_id, name, description, condition, message, error_field, \
     active, owner_plugin, version, created_at, created_by, updated_at, updated_by";

const AUTOMATION_COLUMNS: &str = "id, object_id, name, description, trigger, timing, condition, \
     actions, schedule, active, version, created_at, created_by, updated_at, updated_by";

fn automation_from_row(row: &SqliteRow) -> Result<crate::Automation, ObjectError> {
    let uuid = |column: &str| -> Result<Uuid, ObjectError> {
        Uuid::parse_str(&row.try_get::<String, _>(column)?).map_err(|_| ObjectError::Invariant)
    };
    let time = |column: &str| -> Result<DateTime<Utc>, ObjectError> {
        parse(parse_timestamp(&row.try_get::<String, _>(column)?))
    };
    let actions: String = row.try_get("actions")?;
    Ok(crate::Automation {
        id: uuid("id")?,
        object_id: uuid("object_id")?,
        name: row.try_get("name")?,
        description: row.try_get("description")?,
        trigger: crate::AutomationTrigger::parse(&row.try_get::<String, _>("trigger")?)
            .ok_or(ObjectError::Invariant)?,
        timing: crate::AutomationTiming::parse(&row.try_get::<String, _>("timing")?)
            .ok_or(ObjectError::Invariant)?,
        condition: row.try_get("condition")?,
        actions: serde_json::from_str(&actions).map_err(|_| ObjectError::Invariant)?,
        schedule: row
            .try_get::<Option<String>, _>("schedule")?
            .map(|text| serde_json::from_str(&text))
            .transpose()
            .map_err(|_| ObjectError::Invariant)?,
        active: row.try_get("active")?,
        version: row.try_get("version")?,
        created_at: time("created_at")?,
        created_by: optional_uuid(row, "created_by")?,
        updated_at: time("updated_at")?,
        updated_by: optional_uuid(row, "updated_by")?,
    })
}

const RUN_COLUMNS: &str = "id, automation_id, object_id, record, event, outcome, detail, saves, \
     ran_at, ran_by, correlation_id";

fn run_from_row(row: &SqliteRow) -> Result<crate::AutomationRun, ObjectError> {
    let uuid = |column: &str| -> Result<Uuid, ObjectError> {
        Uuid::parse_str(&row.try_get::<String, _>(column)?).map_err(|_| ObjectError::Invariant)
    };
    Ok(crate::AutomationRun {
        id: uuid("id")?,
        automation_id: uuid("automation_id")?,
        object_id: uuid("object_id")?,
        record: row.try_get("record")?,
        event: crate::SaveEvent::parse(&row.try_get::<String, _>("event")?)
            .ok_or(ObjectError::Invariant)?,
        outcome: crate::RunOutcome::parse(&row.try_get::<String, _>("outcome")?)
            .ok_or(ObjectError::Invariant)?,
        detail: row.try_get("detail")?,
        saves: row.try_get("saves")?,
        ran_at: parse(parse_timestamp(&row.try_get::<String, _>("ran_at")?))?,
        ran_by: optional_uuid(row, "ran_by")?,
        correlation_id: optional_uuid(row, "correlation_id")?,
    })
}

fn schedule_text(automation: &crate::Automation) -> Result<Option<String>, ObjectError> {
    automation
        .schedule
        .as_ref()
        .map(serde_json::to_string)
        .transpose()
        .map_err(|_| ObjectError::Invariant)
}

const JOB_COLUMNS: &str = "id, automation_id, object_id, record_id, record, event, scheduled, due_at, \
     status, attempts, locked_until, last_error, depth, actor_id, correlation_id, created_at, updated_at";

fn job_from_row(row: &SqliteRow) -> Result<crate::AutomationJob, ObjectError> {
    let uuid = |column: &str| -> Result<Uuid, ObjectError> {
        Uuid::parse_str(&row.try_get::<String, _>(column)?).map_err(|_| ObjectError::Invariant)
    };
    let time = |column: &str| -> Result<DateTime<Utc>, ObjectError> {
        parse(parse_timestamp(&row.try_get::<String, _>(column)?))
    };
    Ok(crate::AutomationJob {
        id: uuid("id")?,
        automation_id: uuid("automation_id")?,
        object_id: uuid("object_id")?,
        record_id: uuid("record_id")?,
        record: row.try_get("record")?,
        event: crate::SaveEvent::parse(&row.try_get::<String, _>("event")?)
            .ok_or(ObjectError::Invariant)?,
        scheduled: row.try_get("scheduled")?,
        due_at: time("due_at")?,
        status: crate::JobStatus::parse(&row.try_get::<String, _>("status")?)
            .ok_or(ObjectError::Invariant)?,
        attempts: row.try_get("attempts")?,
        locked_until: row
            .try_get::<Option<String>, _>("locked_until")?
            .map(|text| parse(parse_timestamp(&text)))
            .transpose()?,
        last_error: row.try_get("last_error")?,
        depth: row.try_get("depth")?,
        actor_id: uuid("actor_id")?,
        correlation_id: uuid("correlation_id")?,
        created_at: time("created_at")?,
        updated_at: time("updated_at")?,
    })
}

const BULK_COLUMNS: &str = "id, object, operation, status, total, succeeded, failed, actor_id, \
     correlation_id, locked_until, created_at, updated_at, completed_at";

fn bulk_from_row(row: &SqliteRow) -> Result<crate::BulkJob, ObjectError> {
    let uuid = |column: &str| -> Result<Uuid, ObjectError> {
        Uuid::parse_str(&row.try_get::<String, _>(column)?).map_err(|_| ObjectError::Invariant)
    };
    let time = |column: &str| -> Result<Option<DateTime<Utc>>, ObjectError> {
        row.try_get::<Option<String>, _>(column)?
            .map(|text| parse(parse_timestamp(&text)))
            .transpose()
    };
    Ok(crate::BulkJob {
        id: uuid("id")?,
        object: row.try_get("object")?,
        operation: crate::BulkOperation::parse(&row.try_get::<String, _>("operation")?)
            .ok_or(ObjectError::Invariant)?,
        status: crate::BulkStatus::parse(&row.try_get::<String, _>("status")?)
            .ok_or(ObjectError::Invariant)?,
        total: row.try_get("total")?,
        succeeded: row.try_get("succeeded")?,
        failed: row.try_get("failed")?,
        actor_id: uuid("actor_id")?,
        correlation_id: uuid("correlation_id")?,
        locked_until: time("locked_until")?,
        created_at: time("created_at")?.ok_or(ObjectError::Invariant)?,
        updated_at: time("updated_at")?.ok_or(ObjectError::Invariant)?,
        completed_at: time("completed_at")?,
    })
}

fn bulk_row_from_row(row: &SqliteRow) -> Result<crate::BulkRow, ObjectError> {
    let json = |text: Option<String>| -> Result<Option<Value>, ObjectError> {
        text.map(|text| serde_json::from_str(&text).map_err(|_| ObjectError::Invariant))
            .transpose()
    };
    Ok(crate::BulkRow {
        job_id: Uuid::parse_str(&row.try_get::<String, _>("job_id")?)
            .map_err(|_| ObjectError::Invariant)?,
        index: row.try_get("row_index")?,
        input: json(Some(row.try_get("input")?))?.ok_or(ObjectError::Invariant)?,
        status: crate::BulkRowStatus::parse(&row.try_get::<String, _>("status")?)
            .ok_or(ObjectError::Invariant)?,
        record: row.try_get("record")?,
        errors: json(row.try_get("errors")?)?,
    })
}

fn actions_text(automation: &crate::Automation) -> Result<String, ObjectError> {
    serde_json::to_string(&automation.actions).map_err(|_| ObjectError::Invariant)
}

const QUICK_ACTION_COLUMNS: &str = "q.id, q.object_id, q.name, q.label, q.kind, q.position, \
     q.target_object_id, t.api_name AS target_object, q.target_field, q.fields, q.presets, \
     q.offered_when, q.message, q.owner_plugin, q.confirm, q.version, q.created_at, q.created_by, q.updated_at, q.updated_by";
const QUICK_ACTION_FROM: &str = "FROM quick_actions q LEFT JOIN object_definitions t \
     ON t.tenant_id = q.tenant_id AND t.id = q.target_object_id";

fn quick_action_from_row(row: &SqliteRow) -> Result<crate::QuickAction, ObjectError> {
    let fields: String = row.try_get("fields")?;
    let presets: String = row.try_get("presets")?;
    let offered_when: Option<String> = row.try_get("offered_when")?;
    let message: Option<String> = row.try_get("message")?;
    Ok(crate::QuickAction {
        id: uuid(row, "id")?,
        object_id: uuid(row, "object_id")?,
        name: row.try_get("name")?,
        label: row.try_get("label")?,
        kind: crate::QuickActionKind::parse(&row.try_get::<String, _>("kind")?)
            .ok_or(ObjectError::Invariant)?,
        position: row.try_get("position")?,
        target_object_id: optional_uuid(row, "target_object_id")?,
        target_object: row.try_get("target_object")?,
        target_field: row.try_get("target_field")?,
        fields: serde_json::from_str(&fields).map_err(|_| ObjectError::Invariant)?,
        presets: serde_json::from_str(&presets).map_err(|_| ObjectError::Invariant)?,
        offered_when: offered_when
            .map(|text| serde_json::from_str(&text))
            .transpose()
            .map_err(|_| ObjectError::Invariant)?,
        message: message
            .map(|text| serde_json::from_str(&text))
            .transpose()
            .map_err(|_| ObjectError::Invariant)?,
        owner_plugin: row.try_get("owner_plugin")?,
        confirm: row.try_get("confirm")?,
        version: row.try_get("version")?,
        created_at: time(row, "created_at")?,
        created_by: optional_uuid(row, "created_by")?,
        updated_at: time(row, "updated_at")?,
        updated_by: optional_uuid(row, "updated_by")?,
    })
}

fn offered_when_text(action: &crate::QuickAction) -> Result<Option<String>, ObjectError> {
    action.offered_when.as_ref().map(encode).transpose()
}

fn message_text(action: &crate::QuickAction) -> Result<Option<String>, ObjectError> {
    action.message.as_ref().map(encode).transpose()
}

const RELATED_ACTION_COLUMNS: &str = "id, object_id, field_id, owner_plugin, name, label, \
     fields, presets, offered_to, created_at, updated_at";

fn related_action_from_row(row: &SqliteRow) -> Result<crate::RelatedAction, ObjectError> {
    let json = |column: &str| -> Result<serde_json::Value, ObjectError> {
        serde_json::from_str(&row.try_get::<String, _>(column)?).map_err(|_| ObjectError::Invariant)
    };
    Ok(crate::RelatedAction {
        id: uuid(row, "id")?,
        object_id: uuid(row, "object_id")?,
        field_id: uuid(row, "field_id")?,
        owner_plugin: row.try_get("owner_plugin")?,
        name: row.try_get("name")?,
        label: row.try_get("label")?,
        fields: serde_json::from_value(json("fields")?).map_err(|_| ObjectError::Invariant)?,
        presets: serde_json::from_value(json("presets")?).map_err(|_| ObjectError::Invariant)?,
        offered_to: serde_json::from_value(json("offered_to")?)
            .map_err(|_| ObjectError::Invariant)?,
        created_at: time(row, "created_at")?,
        updated_at: time(row, "updated_at")?,
    })
}

const TIMELINE_COLUMNS: &str = "object_id, owner_plugin, through, date_field_id, open_kind, \
     open_field_id, open_value, created_at, updated_at";

fn timeline_from_row(row: &SqliteRow) -> Result<crate::TimelineSource, ObjectError> {
    let kind: Option<String> = row.try_get("open_kind")?;
    let open = match kind.as_deref() {
        None => None,
        Some("upcoming") => Some(crate::TimelineOpen::Upcoming),
        Some("field_equals") => Some(crate::TimelineOpen::FieldEquals {
            field_id: optional_uuid(row, "open_field_id")?.ok_or(ObjectError::Invariant)?,
            value: row
                .try_get::<Option<String>, _>("open_value")?
                .ok_or(ObjectError::Invariant)?,
        }),
        Some(_) => return Err(ObjectError::Invariant),
    };
    Ok(crate::TimelineSource {
        object_id: uuid(row, "object_id")?,
        owner_plugin: row.try_get("owner_plugin")?,
        through: serde_json::from_str(&row.try_get::<String, _>("through")?)
            .map_err(|_| ObjectError::Invariant)?,
        date_field_id: uuid(row, "date_field_id")?,
        open,
        created_at: time(row, "created_at")?,
        updated_at: time(row, "updated_at")?,
    })
}

fn rule_from_row(row: &SqliteRow) -> Result<ValidationRule, ObjectError> {
    let uuid = |column: &str| -> Result<Uuid, ObjectError> {
        Uuid::parse_str(&row.try_get::<String, _>(column)?).map_err(|_| ObjectError::Invariant)
    };
    let time = |column: &str| -> Result<DateTime<Utc>, ObjectError> {
        parse(parse_timestamp(&row.try_get::<String, _>(column)?))
    };
    Ok(ValidationRule {
        id: uuid("id")?,
        object_id: uuid("object_id")?,
        name: row.try_get("name")?,
        description: row.try_get("description")?,
        condition: row.try_get("condition")?,
        message: row.try_get("message")?,
        error_field: row.try_get("error_field")?,
        active: row.try_get("active")?,
        owner_plugin: row.try_get("owner_plugin")?,
        version: row.try_get("version")?,
        created_at: time("created_at")?,
        created_by: optional_uuid(row, "created_by")?,
        updated_at: time("updated_at")?,
        updated_by: optional_uuid(row, "updated_by")?,
    })
}

fn record_from_row(row: &SqliteRow) -> Result<Record, ObjectError> {
    let values: BTreeMap<String, Value> = serde_json::from_str(&row.try_get::<String, _>("data")?)
        .map_err(|_| ObjectError::Invariant)?;
    Ok(Record {
        id: uuid(row, "id")?,
        object_id: uuid(row, "object_id")?,
        public_id: row.try_get("public_id")?,
        name: row.try_get("name")?,
        owner_id: optional_uuid(row, "owner_id")?,
        record_type_id: optional_uuid(row, "record_type_id")?,
        values,
        version: row.try_get("version")?,
        created_at: time(row, "created_at")?,
        created_by: optional_uuid(row, "created_by")?,
        updated_at: time(row, "updated_at")?,
        updated_by: optional_uuid(row, "updated_by")?,
        touched_at: time(row, "touched_at")?,
        archived_at: optional_time(row, "archived_at")?,
        deleted_at: optional_time(row, "deleted_at")?,
        deleted_by: optional_uuid(row, "deleted_by")?,
        notes: row.try_get("notes")?,
    })
}

impl SqliteObjectTx {
    async fn fields_of(&mut self, object_id: Uuid) -> Result<Vec<FieldDefinition>, ObjectError> {
        let rows = sqlx::query(&format!(
            "SELECT {FIELD_COLUMNS} {FIELD_FROM} \
             WHERE f.tenant_id = ?1 AND f.object_id = ?2 AND f.status = 'active' AND f.suspended = 0 \
             ORDER BY f.position, f.created_at, f.id"
        ))
        .bind(&self.tenant)
        .bind(object_id.to_string())
        .fetch_all(&mut *self.tx)
        .await?;
        rows.iter().map(field_from_row).collect()
    }

    async fn object_where(
        &mut self,
        column: &str,
        value: String,
    ) -> Result<Option<ObjectDefinition>, ObjectError> {
        let row = sqlx::query(&format!(
            "SELECT {OBJECT_COLUMNS} FROM object_definitions WHERE tenant_id = ?1 AND {column} = ?2"
        ))
        .bind(&self.tenant)
        .bind(value)
        .fetch_optional(&mut *self.tx)
        .await?;
        let Some(row) = row else {
            return Ok(None);
        };
        let mut object = object_from_row(&row)?;
        object.fields = self.fields_of(object.id).await?;
        object.suspended_fields = sqlx::query_scalar::<_, String>(
            "SELECT api_name FROM field_definitions \
             WHERE tenant_id = ?1 AND object_id = ?2 AND status = 'active' AND suspended = 1",
        )
        .bind(&self.tenant)
        .bind(object.id.to_string())
        .fetch_all(&mut *self.tx)
        .await?
        .into_iter()
        .collect();
        if let Some(book) = Box::pin(self.labels()).await? {
            book.object(&mut object);
        }
        Ok(Some(object))
    }

    async fn record_where(
        &mut self,
        condition: &str,
        binds: &[String],
    ) -> Result<Option<Record>, ObjectError> {
        let sql = format!(
            "SELECT {RECORD_COLUMNS} FROM records r WHERE r.tenant_id = ?1 AND {condition}"
        );
        let mut query = sqlx::query(&sql).bind(&self.tenant);
        for value in binds {
            query = query.bind(value);
        }
        let row = query.fetch_optional(&mut *self.tx).await?;
        row.as_ref().map(record_from_row).transpose()
    }
}

impl SqliteObjectTx {
    /// Inserts a job, or writes a claimed or finished job's state.
    async fn write_job(
        &mut self,
        job: &crate::AutomationJob,
        from: Option<crate::JobStatus>,
    ) -> Result<bool, ObjectError> {
        let result = if let Some(from) = from {
            self.update_job_from(job, from).await?
        } else {
            sqlx::query(
                "INSERT INTO automation_jobs (tenant_id, id, automation_id, object_id, record_id, record, \
                 event, scheduled, due_at, status, attempts, locked_until, last_error, depth, actor_id, \
                 correlation_id, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, \
                 ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)",
            )
            .bind(&self.tenant)
            .bind(job.id.to_string())
            .bind(job.automation_id.to_string())
            .bind(job.object_id.to_string())
            .bind(job.record_id.to_string())
            .bind(&job.record)
            .bind(job.event.as_str())
            .bind(job.scheduled)
            .bind(timestamp(job.due_at))
            .bind(job.status.as_str())
            .bind(job.attempts)
            .bind(job.locked_until.map(timestamp))
            .bind(&job.last_error)
            .bind(job.depth)
            .bind(job.actor_id.to_string())
            .bind(job.correlation_id.to_string())
            .bind(timestamp(job.created_at))
            .bind(timestamp(job.updated_at))
            .execute(&mut *self.tx)
            .await?
        };
        Ok(result.rows_affected() == 1)
    }

    async fn update_job_from(
        &mut self,
        job: &crate::AutomationJob,
        from: crate::JobStatus,
    ) -> Result<sqlx::sqlite::SqliteQueryResult, ObjectError> {
        Ok(sqlx::query(
            "UPDATE automation_jobs SET due_at = ?1, status = ?2, attempts = ?3, locked_until = ?4, \
             last_error = ?5, updated_at = ?6 WHERE tenant_id = ?7 AND id = ?8 AND status = ?9 \
             AND (status <> 'running' OR attempts = ?10)",
        )
        .bind(timestamp(job.due_at))
        .bind(job.status.as_str())
        .bind(job.attempts)
        .bind(job.locked_until.map(timestamp))
        .bind(&job.last_error)
        .bind(timestamp(job.updated_at))
        .bind(&self.tenant)
        .bind(job.id.to_string())
        .bind(from.as_str())
        .bind(job.attempts)
        .execute(&mut *self.tx)
        .await?)
    }
}

fn bin_record(row: &SqliteRow) -> Result<BinRecord, ObjectError> {
    Ok(BinRecord {
        id: uuid(row, "id")?,
        object_id: uuid(row, "object_id")?,
        public_id: row.try_get("public_id")?,
        name: row.try_get("name")?,
        name_key: row.try_get("name_key")?,
        version: row.try_get("version")?,
        owner_id: optional_uuid(row, "owner_id")?,
        deleted_at: time(row, "deleted_at")?,
        deleted_by: optional_uuid(row, "deleted_by")?,
        matches: row.try_get("matches")?,
        more: row.try_get("more")?,
        place: row.try_get("place")?,
    })
}

fn bin_master(row: &SqliteRow) -> Result<BinMaster, ObjectError> {
    Ok(BinMaster {
        record_id: uuid(row, "record_id")?,
        field_id: uuid(row, "field_id")?,
        object_id: uuid(row, "object_id")?,
        public_id: row.try_get("public_id")?,
        name: row.try_get("name")?,
        version: row.try_get("version")?,
        owner_id: optional_uuid(row, "owner_id")?,
        deleted_at: optional_time(row, "deleted_at")?,
        share: row
            .try_get::<Option<i64>, _>("share")?
            .map(|share| match share {
                2 => ShareAccess::Edit,
                _ => ShareAccess::Read,
            }),
    })
}

#[async_trait]
impl ObjectTx for SqliteObjectTx {
    fn speak(&mut self, language: Option<Language>) {
        self.spoken = Spoken::new(language);
    }

    async fn label_book(&mut self) -> Result<Option<Arc<LabelBook>>, ObjectError> {
        self.labels().await
    }

    async fn plugin_translations(
        &mut self,
        plugin_id: Option<&str>,
    ) -> Result<Vec<MetadataTranslation>, ObjectError> {
        sqlx::query(&format!(
            "SELECT {TRANSLATION_COLUMNS} FROM metadata_translations \
             WHERE tenant_id = ?1 AND source = 'plugin' AND (?2 IS NULL OR plugin_id = ?2)"
        ))
        .bind(&self.tenant)
        .bind(plugin_id)
        .fetch_all(&mut *self.tx)
        .await?
        .iter()
        .map(translation_from_row)
        .collect()
    }

    async fn replace_plugin_translations(
        &mut self,
        plugin_id: Option<&str>,
        rows: &[MetadataTranslation],
    ) -> Result<(), ObjectError> {
        sqlx::query(
            "DELETE FROM metadata_translations \
             WHERE tenant_id = ?1 AND source = 'plugin' AND (?2 IS NULL OR plugin_id = ?2)",
        )
        .bind(&self.tenant)
        .bind(plugin_id)
        .execute(&mut *self.tx)
        .await?;
        let now = Utc::now();
        for row in rows {
            sqlx::query(
                "INSERT INTO metadata_translations (tenant_id, kind, target, key, language, \
                   source, plugin_id, plugin_version, source_text, text, updated_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, 'plugin', ?6, ?7, ?8, ?9, ?10)",
            )
            .bind(&self.tenant)
            .bind(&row.kind)
            .bind(&row.target)
            .bind(&row.key)
            .bind(&row.language)
            .bind(&row.plugin_id)
            .bind(&row.plugin_version)
            .bind(&row.source_text)
            .bind(&row.text)
            .bind(timestamp(now))
            .execute(&mut *self.tx)
            .await?;
        }
        // What was read of them no longer holds.
        if let Spoken::Read(_) = self.spoken {
            self.spoken = Spoken::Source;
        }
        Ok(())
    }

    async fn lock_metadata(&mut self) -> Result<(), ObjectError> {
        self.spoken = Spoken::Source;
        // Workspace transactions begin IMMEDIATE, so they already hold the
        // file's write lock.
        Ok(())
    }

    async fn list_objects(&mut self) -> Result<Vec<ObjectDefinition>, ObjectError> {
        let rows = sqlx::query(&format!(
            "SELECT {OBJECT_COLUMNS} FROM object_definitions \
             WHERE tenant_id = ?1 AND status = 'active' AND suspended = 0 ORDER BY label, api_name"
        ))
        .bind(&self.tenant)
        .fetch_all(&mut *self.tx)
        .await?;
        let definitions = rows
            .iter()
            .map(object_from_row)
            .collect::<Result<_, ObjectError>>()?;
        let mut objects = self.spoken(definitions, LabelBook::object).await?;
        if !matches!(self.spoken, Spoken::Source) {
            // The store ordered them by the labels it holds.
            objects.sort_by_cached_key(|object| {
                (
                    crate::values::name_key(&object.label),
                    object.api_name.clone(),
                )
            });
        }
        Ok(objects)
    }

    async fn object_by_api_name(
        &mut self,
        api_name: &str,
    ) -> Result<Option<ObjectDefinition>, ObjectError> {
        self.object_where("api_name", api_name.to_owned()).await
    }

    async fn object_by_id(&mut self, id: Uuid) -> Result<Option<ObjectDefinition>, ObjectError> {
        self.object_where("id", id.to_string()).await
    }

    async fn key_prefixes(&mut self) -> Result<Vec<String>, ObjectError> {
        Ok(
            sqlx::query_scalar("SELECT key_prefix FROM object_definitions WHERE tenant_id = ?1")
                .bind(&self.tenant)
                .fetch_all(&mut *self.tx)
                .await?,
        )
    }

    async fn objects_owned_by(
        &mut self,
        plugin_id: &str,
    ) -> Result<Vec<ObjectDefinition>, ObjectError> {
        let rows = sqlx::query(&format!(
            "SELECT {OBJECT_COLUMNS} FROM object_definitions \
             WHERE tenant_id = ?1 AND owner_plugin = ?2 AND status = 'active' ORDER BY api_name"
        ))
        .bind(&self.tenant)
        .bind(plugin_id)
        .fetch_all(&mut *self.tx)
        .await?;
        let definitions = rows
            .iter()
            .map(object_from_row)
            .collect::<Result<_, ObjectError>>()?;
        self.spoken(definitions, LabelBook::object).await
    }

    async fn fields_referencing_object(
        &mut self,
        object_id: Uuid,
    ) -> Result<Vec<FieldDefinition>, ObjectError> {
        let rows = sqlx::query(&format!(
            "SELECT {FIELD_COLUMNS} {FIELD_FROM} \
             WHERE f.tenant_id = ?1 AND f.status = 'active' AND f.suspended = 0 AND (f.reference_object_id = ?2 \
               OR EXISTS (SELECT 1 FROM field_reference_objects fo WHERE fo.tenant_id = f.tenant_id \
                 AND fo.field_id = f.id AND fo.object_id = ?2))"
        ))
        .bind(&self.tenant)
        .bind(object_id.to_string())
        .fetch_all(&mut *self.tx)
        .await?;
        let definitions = rows
            .iter()
            .map(field_from_row)
            .collect::<Result<_, ObjectError>>()?;
        self.spoken(definitions, LabelBook::field).await
    }

    async fn related_to_fields_holding(
        &mut self,
        object_id: Uuid,
    ) -> Result<Vec<FieldDefinition>, ObjectError> {
        let rows = sqlx::query(&format!(
            "SELECT {FIELD_COLUMNS} {FIELD_FROM} \
             WHERE f.tenant_id = ?1 AND f.status = 'active' AND f.suspended = 0 AND f.field_type = 'related_to' \
               AND EXISTS (SELECT 1 FROM record_references rr JOIN records t \
                 ON t.tenant_id = rr.tenant_id AND t.id = rr.target_id \
                 WHERE rr.tenant_id = f.tenant_id AND rr.field_id = f.id AND t.object_id = ?2)"
        ))
        .bind(&self.tenant)
        .bind(object_id.to_string())
        .fetch_all(&mut *self.tx)
        .await?;
        let definitions = rows
            .iter()
            .map(field_from_row)
            .collect::<Result<_, ObjectError>>()?;
        self.spoken(definitions, LabelBook::field).await
    }

    async fn insert_object(&mut self, object: &ObjectDefinition) -> Result<(), ObjectError> {
        self.spoken.check_writes_source()?;
        sqlx::query(
            "INSERT INTO object_definitions (tenant_id, id, api_name, label, plural_label, description, \
               origin, owner_plugin, key_prefix, name_label, sharing_model, searchable, in_navigation, \
               status, version, created_at, created_by, updated_at, updated_by, grant_hierarchy, track_history, \
               suspended, path_field, dormant, name_from, resource, name_auto, calendar_start, calendar_end, notes_enabled, device_pin) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28, ?29, ?30, ?31)",
        )
        .bind(&self.tenant)
        .bind(object.id.to_string())
        .bind(&object.api_name)
        .bind(&object.label)
        .bind(&object.plural_label)
        .bind(&object.description)
        .bind(object.origin.as_str())
        .bind(&object.owner_plugin)
        .bind(&object.key_prefix)
        .bind(&object.name_label)
        .bind(object.sharing_model.as_str())
        .bind(object.searchable)
        .bind(object.in_navigation)
        .bind(object.status.as_str())
        .bind(object.version)
        .bind(timestamp(object.created_at))
        .bind(text(object.created_by))
        .bind(timestamp(object.updated_at))
        .bind(text(object.updated_by))
        .bind(object.grant_hierarchy)
        .bind(object.track_history)
        .bind(object.suspended)
        .bind(&object.path_field)
        .bind(object.dormant)
        .bind(name_from_json(object))
        .bind(&object.resource)
        .bind(name_auto_json(object))
        .bind(&object.calendar_start)
        .bind(&object.calendar_end)
        .bind(object.notes_enabled)
        .bind(device_pin_json(object))
        .execute(&mut *self.tx)
        .await
        .map_err(|error| conflict_on_unique(error, "objects.duplicate_api_name"))?;
        Ok(())
    }

    async fn update_object(
        &mut self,
        object: &ObjectDefinition,
        expected_version: i64,
    ) -> Result<bool, ObjectError> {
        self.spoken.check_writes_source()?;
        let updated = sqlx::query(
            "UPDATE object_definitions SET label = ?4, plural_label = ?5, description = ?6, \
               name_label = ?7, sharing_model = ?8, searchable = ?9, in_navigation = ?10, \
               status = ?11, version = ?12, updated_at = ?13, updated_by = ?14, \
               grant_hierarchy = ?15, track_history = ?16, suspended = ?17, path_field = ?18, dormant = ?19, name_from = ?20, resource = ?21, name_auto = ?22, calendar_start = ?23, calendar_end = ?24, notes_enabled = ?25, device_pin = ?26, \
               deleted_at = CASE WHEN ?11 = 'deleted' THEN coalesce(deleted_at, ?13) END \
             WHERE tenant_id = ?1 AND id = ?2 AND version = ?3",
        )
        .bind(&self.tenant)
        .bind(object.id.to_string())
        .bind(expected_version)
        .bind(&object.label)
        .bind(&object.plural_label)
        .bind(&object.description)
        .bind(&object.name_label)
        .bind(object.sharing_model.as_str())
        .bind(object.searchable)
        .bind(object.in_navigation)
        .bind(object.status.as_str())
        .bind(object.version)
        .bind(timestamp(object.updated_at))
        .bind(text(object.updated_by))
        .bind(object.grant_hierarchy)
        .bind(object.track_history)
        .bind(object.suspended)
        .bind(&object.path_field)
        .bind(object.dormant)
        .bind(name_from_json(object))
        .bind(&object.resource)
        .bind(name_auto_json(object))
        .bind(&object.calendar_start)
        .bind(&object.calendar_end)
        .bind(object.notes_enabled)
        .bind(device_pin_json(object))
        .execute(&mut *self.tx)
        .await?
        .rows_affected();
        Ok(updated == 1)
    }

    async fn insert_field(&mut self, field: &FieldDefinition) -> Result<(), ObjectError> {
        self.spoken.check_writes_source()?;
        sqlx::query(
            "INSERT INTO field_definitions (tenant_id, id, object_id, api_name, label, description, \
               field_type, origin, required, unique_value, indexed, searchable, max_length, scale, \
               options, default_value, reference_object_id, delete_behaviour, position, status, \
               version, created_at, created_by, updated_at, updated_by, track_history, formula, formula_type, \
               rollup_function, rollup_relationship_id, rollup_field_id, lookup_filter, \
               read_permission, write_permission, governance, read_only, plugin_settings, hierarchy, shown_for, extensible) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, \
               ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28, ?29, ?30, ?31, ?32, ?33, ?34, ?35, ?36, \
               ?37, ?38, ?39, ?40)",
        )
        .bind(&self.tenant)
        .bind(field.id.to_string())
        .bind(field.object_id.to_string())
        .bind(&field.api_name)
        .bind(&field.label)
        .bind(&field.description)
        .bind(field.field_type.as_str())
        .bind(field.origin.as_str())
        .bind(field.required)
        .bind(field.unique)
        .bind(field.indexed)
        .bind(field.searchable)
        .bind(field.max_length)
        .bind(field.scale)
        .bind(encode(&field.options)?)
        .bind(field.default_value.as_ref().map(encode).transpose()?)
        .bind(text(field.reference_object_id))
        .bind(field.delete_behaviour.map(DeleteBehaviour::as_str))
        .bind(field.position)
        .bind(field.status.as_str())
        .bind(field.version)
        .bind(timestamp(field.created_at))
        .bind(text(field.created_by))
        .bind(timestamp(field.updated_at))
        .bind(text(field.updated_by))
        .bind(field.track_history)
        .bind(&field.formula)
        .bind(field.formula_type.map(FieldType::as_str))
        .bind(field.rollup.as_ref().map(|rollup| rollup.function.as_str()))
        .bind(text(field.rollup.as_ref().map(|rollup| rollup.relationship_id)))
        .bind(text(field.rollup.as_ref().and_then(|rollup| rollup.field_id)))
        .bind(&field.lookup_filter)
        .bind(&field.read_permission)
        .bind(&field.write_permission)
        .bind(governance_column(&field.governance)?)
        .bind(field.read_only)
        .bind(field.plugin_settings.as_ref().map(encode).transpose()?)
        .bind(field.hierarchy)
        .bind(shown_for_json(field))
        .bind(field.extensible)
        .execute(&mut *self.tx)
        .await
        .map_err(|error| conflict_on_unique(error, "objects.duplicate_api_name"))?;
        self.write_reference_objects(field).await
    }

    async fn update_field(
        &mut self,
        field: &FieldDefinition,
        expected_version: i64,
    ) -> Result<bool, ObjectError> {
        self.spoken.check_writes_source()?;
        let updated = sqlx::query(
            "UPDATE field_definitions SET label = ?4, description = ?5, required = ?6, indexed = ?7, \
               searchable = ?8, max_length = ?9, options = ?10, default_value = ?11, position = ?12, \
               status = ?13, version = ?14, updated_at = ?15, updated_by = ?16, \
               track_history = ?17, formula = ?18, lookup_filter = ?19, \
               read_permission = ?20, write_permission = ?21, governance = ?22, \
               read_only = ?23, unique_value = ?24, plugin_settings = ?25, shown_for = ?26, extensible = ?27, \
               deleted_at = CASE WHEN ?13 = 'deleted' THEN coalesce(deleted_at, ?15) END \
             WHERE tenant_id = ?1 AND id = ?2 AND version = ?3",
        )
        .bind(&self.tenant)
        .bind(field.id.to_string())
        .bind(expected_version)
        .bind(&field.label)
        .bind(&field.description)
        .bind(field.required)
        .bind(field.indexed)
        .bind(field.searchable)
        .bind(field.max_length)
        .bind(encode(&field.options)?)
        .bind(field.default_value.as_ref().map(encode).transpose()?)
        .bind(field.position)
        .bind(field.status.as_str())
        .bind(field.version)
        .bind(timestamp(field.updated_at))
        .bind(text(field.updated_by))
        .bind(field.track_history)
        .bind(&field.formula)
        .bind(&field.lookup_filter)
        .bind(&field.read_permission)
        .bind(&field.write_permission)
        .bind(governance_column(&field.governance)?)
        .bind(field.read_only)
        .bind(field.unique)
        .bind(field.plugin_settings.as_ref().map(encode).transpose()?)
        .bind(shown_for_json(field))
        .bind(field.extensible)
        .execute(&mut *self.tx)
        .await?
        .rows_affected();
        if updated == 1 {
            self.write_reference_objects(field).await?;
        }
        Ok(updated == 1)
    }

    async fn drop_field_index(&mut self, field_id: Uuid) -> Result<(), ObjectError> {
        for table in ["record_index", "record_unique", "record_references"] {
            sqlx::query(&format!(
                "DELETE FROM {table} WHERE tenant_id = ?1 AND field_id = ?2"
            ))
            .bind(&self.tenant)
            .bind(field_id.to_string())
            .execute(&mut *self.tx)
            .await?;
        }
        Ok(())
    }

    async fn grants(
        &mut self,
        role_ids: &[Uuid],
    ) -> Result<BTreeMap<Uuid, AccessFlags>, ObjectError> {
        if role_ids.is_empty() {
            return Ok(BTreeMap::new());
        }
        let mut sql: QueryBuilder<Sqlite> = QueryBuilder::new(
            "SELECT object_id, max(can_read) AS can_read, max(can_create) AS can_create, \
               max(can_edit) AS can_edit, max(can_delete) AS can_delete, \
               max(view_all) AS view_all, max(modify_all) AS modify_all, \
               max(customise) AS customise \
             FROM object_permissions WHERE tenant_id = ",
        );
        sql.push_bind(self.tenant.clone()).push(" AND role_id IN (");
        let mut separated = sql.separated(", ");
        for role in role_ids {
            separated.push_bind(role.to_string());
        }
        sql.push(") GROUP BY object_id");
        let rows = sql.build().fetch_all(&mut *self.tx).await?;
        rows.iter()
            .map(|row| {
                Ok((
                    uuid(row, "object_id")?,
                    AccessFlags {
                        read: flag(row, "can_read")?,
                        create: flag(row, "can_create")?,
                        edit: flag(row, "can_edit")?,
                        delete: flag(row, "can_delete")?,
                        view_all: flag(row, "view_all")?,
                        modify_all: flag(row, "modify_all")?,
                        customise: flag(row, "customise")?,
                    },
                ))
            })
            .collect()
    }

    async fn object_permissions(
        &mut self,
        object_id: Uuid,
    ) -> Result<Vec<RolePermission>, ObjectError> {
        let rows = sqlx::query(
            "SELECT role_id, can_read, can_create, can_edit, can_delete, view_all, modify_all, customise \
             FROM object_permissions WHERE tenant_id = ?1 AND object_id = ?2 ORDER BY role_id",
        )
        .bind(&self.tenant)
        .bind(object_id.to_string())
        .fetch_all(&mut *self.tx)
        .await?;
        rows.iter()
            .map(|row| {
                Ok(RolePermission {
                    role_id: uuid(row, "role_id")?,
                    access: AccessFlags {
                        read: flag(row, "can_read")?,
                        create: flag(row, "can_create")?,
                        edit: flag(row, "can_edit")?,
                        delete: flag(row, "can_delete")?,
                        view_all: flag(row, "view_all")?,
                        modify_all: flag(row, "modify_all")?,
                        customise: flag(row, "customise")?,
                    },
                })
            })
            .collect()
    }

    async fn set_object_permission(
        &mut self,
        object_id: Uuid,
        permission: &RolePermission,
        actor: Uuid,
    ) -> Result<(), ObjectError> {
        let access = permission.access;
        if access == AccessFlags::default() {
            sqlx::query(
                "DELETE FROM object_permissions WHERE tenant_id = ?1 AND object_id = ?2 AND role_id = ?3",
            )
            .bind(&self.tenant)
            .bind(object_id.to_string())
            .bind(permission.role_id.to_string())
            .execute(&mut *self.tx)
            .await?;
            return Ok(());
        }
        sqlx::query(
            "INSERT INTO object_permissions (tenant_id, object_id, role_id, can_read, can_create, \
               can_edit, can_delete, view_all, modify_all, customise, updated_at, updated_by) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12) \
             ON CONFLICT (tenant_id, object_id, role_id) DO UPDATE SET \
               can_read = excluded.can_read, can_create = excluded.can_create, \
               can_edit = excluded.can_edit, can_delete = excluded.can_delete, \
               view_all = excluded.view_all, modify_all = excluded.modify_all, customise = excluded.customise, \
               updated_at = excluded.updated_at, updated_by = excluded.updated_by",
        )
        .bind(&self.tenant)
        .bind(object_id.to_string())
        .bind(permission.role_id.to_string())
        .bind(access.read)
        .bind(access.create)
        .bind(access.edit)
        .bind(access.delete)
        .bind(access.view_all)
        .bind(access.modify_all)
        .bind(access.customise)
        .bind(timestamp(Utc::now()))
        .bind(actor.to_string())
        .execute(&mut *self.tx)
        .await?;
        Ok(())
    }

    async fn next_record_sequence(&mut self, object_id: Uuid) -> Result<u64, ObjectError> {
        let sequence: i64 = sqlx::query_scalar(
            "UPDATE object_definitions SET record_sequence = record_sequence + 1 \
             WHERE tenant_id = ?1 AND id = ?2 RETURNING record_sequence",
        )
        .bind(&self.tenant)
        .bind(object_id.to_string())
        .fetch_one(&mut *self.tx)
        .await?;
        u64::try_from(sequence).map_err(|_| ObjectError::Invariant)
    }

    async fn next_name_sequence(&mut self, object_id: Uuid) -> Result<u64, ObjectError> {
        let sequence: i64 = sqlx::query_scalar(
            "UPDATE object_definitions SET name_sequence = name_sequence + 1 \
             WHERE tenant_id = ?1 AND id = ?2 RETURNING name_sequence",
        )
        .bind(&self.tenant)
        .bind(object_id.to_string())
        .fetch_one(&mut *self.tx)
        .await?;
        u64::try_from(sequence).map_err(|_| ObjectError::Invariant)
    }

    async fn raise_name_sequence(
        &mut self,
        object_id: Uuid,
        at_least: u64,
    ) -> Result<(), ObjectError> {
        sqlx::query(
            "UPDATE object_definitions SET name_sequence = max(name_sequence, ?3) \
             WHERE tenant_id = ?1 AND id = ?2",
        )
        .bind(&self.tenant)
        .bind(object_id.to_string())
        .bind(i64::try_from(at_least).map_err(|_| ObjectError::Invariant)?)
        .execute(&mut *self.tx)
        .await?;
        Ok(())
    }

    async fn raise_record_sequence(
        &mut self,
        object_id: Uuid,
        at_least: u64,
    ) -> Result<u64, ObjectError> {
        let at_least = i64::try_from(at_least).map_err(|_| ObjectError::Invariant)?;
        let sequence: i64 = sqlx::query_scalar(
            "UPDATE object_definitions SET record_sequence = max(record_sequence, ?3) \
             WHERE tenant_id = ?1 AND id = ?2 RETURNING record_sequence",
        )
        .bind(&self.tenant)
        .bind(object_id.to_string())
        .bind(at_least)
        .fetch_one(&mut *self.tx)
        .await?;
        u64::try_from(sequence).map_err(|_| ObjectError::Invariant)
    }

    async fn insert_record(&mut self, record: &Record) -> Result<(), ObjectError> {
        sqlx::query(
            "INSERT INTO records (tenant_id, id, object_id, public_id, name, name_key, owner_id, \
               record_type_id, data, version, created_at, created_by, updated_at, updated_by, \
               touched_at, archived_at, deleted_at, notes, deleted_by) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19)",
        )
        .bind(&self.tenant)
        .bind(record.id.to_string())
        .bind(record.object_id.to_string())
        .bind(&record.public_id)
        .bind(&record.name)
        .bind(name_key(&record.name))
        .bind(text(record.owner_id))
        .bind(text(record.record_type_id))
        .bind(encode(&record.values)?)
        .bind(record.version)
        .bind(timestamp(record.created_at))
        .bind(text(record.created_by))
        .bind(timestamp(record.updated_at))
        .bind(text(record.updated_by))
        .bind(timestamp(record.touched_at))
        .bind(record.archived_at.map(timestamp))
        .bind(record.deleted_at.map(timestamp))
        .bind(&record.notes)
        .bind(text(record.deleted_by))
        .execute(&mut *self.tx)
        .await?;
        Ok(())
    }

    async fn update_record(
        &mut self,
        record: &Record,
        expected_version: i64,
    ) -> Result<bool, ObjectError> {
        let updated = sqlx::query(
            "UPDATE records SET name = ?4, name_key = ?5, owner_id = ?6, record_type_id = ?7, \
               data = ?8, version = ?9, updated_at = ?10, updated_by = ?11, touched_at = ?12, \
               archived_at = ?13, deleted_at = ?14, notes = ?15, deleted_by = ?16 \
             WHERE tenant_id = ?1 AND id = ?2 AND version = ?3",
        )
        .bind(&self.tenant)
        .bind(record.id.to_string())
        .bind(expected_version)
        .bind(&record.name)
        .bind(name_key(&record.name))
        .bind(text(record.owner_id))
        .bind(text(record.record_type_id))
        .bind(encode(&record.values)?)
        .bind(record.version)
        .bind(timestamp(record.updated_at))
        .bind(text(record.updated_by))
        .bind(timestamp(record.touched_at))
        .bind(record.archived_at.map(timestamp))
        .bind(record.deleted_at.map(timestamp))
        .bind(&record.notes)
        .bind(text(record.deleted_by))
        .execute(&mut *self.tx)
        .await?
        .rows_affected();
        Ok(updated == 1)
    }

    async fn record(
        &mut self,
        object_id: Uuid,
        public_id: &str,
    ) -> Result<Option<Record>, ObjectError> {
        self.record_where(
            "r.object_id = ?2 AND r.public_id = ?3",
            &[object_id.to_string(), public_id.to_owned()],
        )
        .await
    }

    async fn record_by_public_id(
        &mut self,
        public_id: &str,
    ) -> Result<Option<Record>, ObjectError> {
        self.record_where("r.public_id = ?2", &[public_id.to_owned()])
            .await
    }

    async fn record_by_id(&mut self, id: Uuid) -> Result<Option<Record>, ObjectError> {
        self.record_where("r.id = ?2", &[id.to_string()]).await
    }

    async fn replace_index(
        &mut self,
        record_id: Uuid,
        index: &RecordIndex,
    ) -> Result<(), ObjectError> {
        let record = record_id.to_string();
        for table in [
            "record_index",
            "record_unique",
            "record_references",
            "record_search_terms",
        ] {
            sqlx::query(&format!(
                "DELETE FROM {table} WHERE tenant_id = ?1 AND record_id = ?2"
            ))
            .bind(&self.tenant)
            .bind(&record)
            .execute(&mut *self.tx)
            .await?;
        }
        for chunk in index.search.chunks(200) {
            let mut insert: QueryBuilder<Sqlite> = QueryBuilder::new(
                "INSERT INTO record_search_terms (tenant_id, term, record_id, weight) ",
            );
            insert.push_values(chunk, |mut row, term| {
                row.push_bind(self.tenant.clone())
                    .push_bind(term.term.clone())
                    .push_bind(record.clone())
                    .push_bind(term.weight);
            });
            insert.build().execute(&mut *self.tx).await?;
        }
        for entry in &index.entries {
            let (text_value, number, time_value) = match &entry.value {
                IndexValue::Text(value) => (Some(value.clone()), None, None),
                IndexValue::Number(value) => (None, Some(*value), None),
                IndexValue::Time(value) => (None, None, Some(timestamp(*value))),
            };
            sqlx::query(
                "INSERT INTO record_index (tenant_id, field_id, record_id, text_value, number_value, time_value) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )
            .bind(&self.tenant)
            .bind(entry.field_id.to_string())
            .bind(&record)
            .bind(text_value)
            .bind(number)
            .bind(time_value)
            .execute(&mut *self.tx)
            .await?;
        }
        for unique in &index.uniques {
            let inserted = sqlx::query(
                "INSERT INTO record_unique (tenant_id, field_id, value_key, record_id) \
                 VALUES (?1, ?2, ?3, ?4) ON CONFLICT DO NOTHING",
            )
            .bind(&self.tenant)
            .bind(unique.field_id.to_string())
            .bind(&unique.value_key)
            .bind(&record)
            .execute(&mut *self.tx)
            .await?
            .rows_affected();
            if inserted == 0 {
                return Err(ObjectError::Conflict("records.duplicate_value"));
            }
        }
        for reference in &index.references {
            sqlx::query(
                "INSERT INTO record_references (tenant_id, field_id, record_id, target_id) \
                 VALUES (?1, ?2, ?3, ?4)",
            )
            .bind(&self.tenant)
            .bind(reference.field_id.to_string())
            .bind(&record)
            .bind(reference.target_id.to_string())
            .execute(&mut *self.tx)
            .await?;
        }
        Ok(())
    }

    async fn referencing(&mut self, target_id: Uuid) -> Result<Vec<(Uuid, Uuid)>, ObjectError> {
        let rows: Vec<(String, String)> = sqlx::query_as(
            "SELECT rr.field_id, rr.record_id FROM record_references rr \
             JOIN records r ON r.tenant_id = rr.tenant_id AND r.id = rr.record_id \
             WHERE rr.tenant_id = ?1 AND rr.target_id = ?2 AND r.deleted_at IS NULL \
             ORDER BY rr.record_id",
        )
        .bind(&self.tenant)
        .bind(target_id.to_string())
        .fetch_all(&mut *self.tx)
        .await?;
        rows.into_iter()
            .map(|(field, record)| {
                Ok((
                    Uuid::parse_str(&field).map_err(|_| ObjectError::Invariant)?,
                    Uuid::parse_str(&record).map_err(|_| ObjectError::Invariant)?,
                ))
            })
            .collect()
    }

    async fn referencing_through(
        &mut self,
        target_id: Uuid,
        field_id: Uuid,
        after: Option<Uuid>,
        limit: i64,
    ) -> Result<Vec<Record>, ObjectError> {
        let sql = format!(
            "SELECT {RECORD_COLUMNS} FROM record_references rr \
             JOIN records r ON r.tenant_id = rr.tenant_id AND r.id = rr.record_id \
             WHERE rr.tenant_id = ?1 AND rr.target_id = ?2 AND rr.field_id = ?3 \
               AND r.deleted_at IS NULL AND (?4 IS NULL OR rr.record_id > ?4) \
             ORDER BY rr.record_id LIMIT ?5"
        );
        let rows = sqlx::query(&sql)
            .bind(&self.tenant)
            .bind(target_id.to_string())
            .bind(field_id.to_string())
            .bind(after.map(|id| id.to_string()))
            .bind(limit)
            .fetch_all(&mut *self.tx)
            .await?;
        rows.iter().map(record_from_row).collect()
    }

    async fn referencing_object_records(
        &mut self,
        field_id: Uuid,
        object_id: Uuid,
    ) -> Result<Vec<Uuid>, ObjectError> {
        let rows: Vec<String> = sqlx::query_scalar(
            "SELECT rr.record_id FROM record_references rr \
             JOIN records r ON r.tenant_id = rr.tenant_id AND r.id = rr.record_id \
             JOIN records t ON t.tenant_id = rr.tenant_id AND t.id = rr.target_id \
             WHERE rr.tenant_id = ?1 AND rr.field_id = ?2 AND t.object_id = ?3 \
               AND r.deleted_at IS NULL \
             ORDER BY rr.record_id",
        )
        .bind(&self.tenant)
        .bind(field_id.to_string())
        .bind(object_id.to_string())
        .fetch_all(&mut *self.tx)
        .await?;
        rows.iter()
            .map(|id| Uuid::parse_str(id).map_err(|_| ObjectError::Invariant))
            .collect()
    }

    async fn list_records(
        &mut self,
        object_id: Uuid,
        query: &RecordQuery,
    ) -> Result<Vec<Record>, ObjectError> {
        let mut sql: QueryBuilder<Sqlite> = QueryBuilder::new(format!(
            "SELECT {RECORD_COLUMNS} FROM records r WHERE r.tenant_id = "
        ));
        sql.push_bind(self.tenant.clone())
            .push(" AND r.object_id = ")
            .push_bind(object_id.to_string());
        sql.push(query.status.condition());
        if let Some(owner) = query.owner {
            sql.push(" AND r.owner_id = ").push_bind(owner.to_string());
        }
        if let Some(after) = query.touched_after {
            sql.push(" AND r.touched_at > ").push_bind(timestamp(after));
        }
        if let Some(visibility) = &query.visibility {
            // A detail is visible when its master is (ADR 0025).
            let target = if let Some(field_id) = visibility.master {
                sql.push(
                    " AND EXISTS (SELECT 1 FROM record_references mr JOIN records m \
                     ON m.tenant_id = mr.tenant_id AND m.id = mr.target_id \
                     WHERE mr.tenant_id = r.tenant_id AND mr.record_id = r.id AND mr.field_id = ",
                )
                .push_bind(field_id.to_string());
                "m"
            } else {
                "r"
            };
            sql.push(format!(" AND ({target}.owner_id IN ("));
            for (position, owner) in visibility.owners.iter().enumerate() {
                if position > 0 {
                    sql.push(", ");
                }
                sql.push_bind(owner.to_string());
            }
            sql.push(format!(
                ") OR EXISTS (SELECT 1 FROM record_shares s WHERE s.tenant_id = {target}.tenant_id \
                 AND s.record_id = {target}.id AND ((s.grantee_kind = 'user' AND s.grantee_id = "
            ))
            .push_bind(visibility.user_id.to_string())
            .push(")");
            if !visibility.role_ids.is_empty() {
                sql.push(" OR (s.grantee_kind = 'role' AND s.grantee_id IN (");
                for (position, role) in visibility.role_ids.iter().enumerate() {
                    if position > 0 {
                        sql.push(", ");
                    }
                    sql.push_bind(role.to_string());
                }
                sql.push("))");
            }
            sql.push(")))");
            if visibility.master.is_some() {
                sql.push(")");
            }
        }
        if let Some(term) = &query.name_contains {
            sql.push(" AND instr(r.name_key, ")
                .push_bind(term.clone())
                .push(") > 0");
        }
        // Each filter is an `IN` list from the pivot index, bound to the
        // tenant: a selective filter drives the list instead of being
        // probed for every record of the object (#313).
        for filter in &query.filters {
            sql.push(" AND r.id IN (SELECT i.record_id FROM record_index i WHERE i.tenant_id = ")
                .push_bind(self.tenant.clone())
                .push(" AND i.field_id = ")
                .push_bind(filter.field_id.to_string());
            sql.push(" AND (");
            for (index, value) in filter.values.iter().enumerate() {
                if index > 0 {
                    sql.push(" OR ");
                }
                match value {
                    IndexValue::Text(value) => sql.push("i.text_value = ").push_bind(value.clone()),
                    IndexValue::Number(value) => sql.push("i.number_value = ").push_bind(*value),
                    IndexValue::Time(value) => {
                        sql.push("i.time_value = ").push_bind(timestamp(*value))
                    }
                };
            }
            if filter.values.is_empty() {
                sql.push("1 = 0");
            }
            sql.push("))");
        }
        let column = match query.sort {
            RecordSort::Name => "r.name_key",
            RecordSort::CreatedAt => "r.created_at",
            RecordSort::UpdatedAt => "r.updated_at",
            RecordSort::TouchedAt => "r.touched_at",
        };
        let (comparison, direction) = match query.direction {
            SortDirection::Asc => (">", "ASC"),
            SortDirection::Desc => ("<", "DESC"),
        };
        if let Some(cursor) = &query.after {
            if query.sort != RecordSort::Name && parse_timestamp(&cursor.sort_value).is_none() {
                return Err(ObjectError::invalid(
                    "cursor",
                    "records.cursor_invalid",
                    "start the list again",
                ));
            }
            sql.push(format!(" AND ({column}, r.id) {comparison} ("))
                .push_bind(cursor.sort_value.clone())
                .push(", ")
                .push_bind(cursor.id.to_string())
                .push(")");
        }
        sql.push(format!(
            " ORDER BY {column} {direction}, r.id {direction} LIMIT "
        ))
        .push_bind(i64::from(query.limit) + 1);
        let rows = sql.build().fetch_all(&mut *self.tx).await?;
        rows.iter().map(record_from_row).collect()
    }

    async fn record_shares(&mut self, record_id: Uuid) -> Result<Vec<RecordShare>, ObjectError> {
        let rows = sqlx::query(
            "SELECT grantee_kind, grantee_id, access, created_at, created_by FROM record_shares \
             WHERE tenant_id = ?1 AND record_id = ?2 ORDER BY grantee_kind, created_at, grantee_id",
        )
        .bind(&self.tenant)
        .bind(record_id.to_string())
        .fetch_all(&mut *self.tx)
        .await?;
        rows.iter()
            .map(|row| {
                Ok(RecordShare {
                    grantee_kind: parse(GranteeKind::parse(
                        &row.try_get::<String, _>("grantee_kind")?,
                    ))?,
                    grantee_id: uuid(row, "grantee_id")?,
                    access: parse(ShareAccess::parse(&row.try_get::<String, _>("access")?))?,
                    created_at: time(row, "created_at")?,
                    created_by: optional_uuid(row, "created_by")?,
                })
            })
            .collect()
    }

    async fn share_access(
        &mut self,
        record_id: Uuid,
        user_id: Uuid,
        role_ids: &[Uuid],
    ) -> Result<Option<ShareAccess>, ObjectError> {
        let mut sql: QueryBuilder<Sqlite> =
            QueryBuilder::new("SELECT access FROM record_shares WHERE tenant_id = ");
        sql.push_bind(self.tenant.clone())
            .push(" AND record_id = ")
            .push_bind(record_id.to_string())
            .push(" AND ((grantee_kind = 'user' AND grantee_id = ")
            .push_bind(user_id.to_string())
            .push(")");
        if !role_ids.is_empty() {
            sql.push(" OR (grantee_kind = 'role' AND grantee_id IN (");
            for (position, role) in role_ids.iter().enumerate() {
                if position > 0 {
                    sql.push(", ");
                }
                sql.push_bind(role.to_string());
            }
            sql.push("))");
        }
        sql.push(")");
        let access: Vec<String> = sql.build_query_scalar().fetch_all(&mut *self.tx).await?;
        Ok(access
            .iter()
            .filter_map(|value| ShareAccess::parse(value))
            .max())
    }

    async fn put_share(&mut self, record_id: Uuid, share: &RecordShare) -> Result<(), ObjectError> {
        sqlx::query(
            "INSERT INTO record_shares (tenant_id, record_id, grantee_kind, grantee_id, access, created_at, created_by) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) \
             ON CONFLICT (tenant_id, record_id, grantee_kind, grantee_id) DO UPDATE SET access = excluded.access",
        )
        .bind(&self.tenant)
        .bind(record_id.to_string())
        .bind(share.grantee_kind.as_str())
        .bind(share.grantee_id.to_string())
        .bind(share.access.as_str())
        .bind(timestamp(share.created_at))
        .bind(text(share.created_by))
        .execute(&mut *self.tx)
        .await?;
        Ok(())
    }

    async fn delete_share(
        &mut self,
        record_id: Uuid,
        grantee_kind: GranteeKind,
        grantee_id: Uuid,
    ) -> Result<bool, ObjectError> {
        let deleted = sqlx::query(
            "DELETE FROM record_shares WHERE tenant_id = ?1 AND record_id = ?2 \
             AND grantee_kind = ?3 AND grantee_id = ?4",
        )
        .bind(&self.tenant)
        .bind(record_id.to_string())
        .bind(grantee_kind.as_str())
        .bind(grantee_id.to_string())
        .execute(&mut *self.tx)
        .await?
        .rows_affected();
        Ok(deleted == 1)
    }

    async fn delete_shares(&mut self, record_id: Uuid) -> Result<u64, ObjectError> {
        Ok(
            sqlx::query("DELETE FROM record_shares WHERE tenant_id = ?1 AND record_id = ?2")
                .bind(&self.tenant)
                .bind(record_id.to_string())
                .execute(&mut *self.tx)
                .await?
                .rows_affected(),
        )
    }

    async fn append_history(&mut self, entries: &[HistoryEntry]) -> Result<(), ObjectError> {
        for entry in entries {
            sqlx::query(
                "INSERT INTO record_history (tenant_id, id, record_id, object_id, kind, field, \
                   old_value, new_value, changed_at, changed_by, correlation_id, source_kind, \
                   source_detail, version) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
            )
            .bind(&self.tenant)
            .bind(entry.id.to_string())
            .bind(entry.record_id.to_string())
            .bind(entry.object_id.to_string())
            .bind(entry.kind.as_str())
            .bind(&entry.field)
            .bind(entry.old_value.as_ref().map(encode).transpose()?)
            .bind(entry.new_value.as_ref().map(encode).transpose()?)
            .bind(timestamp(entry.changed_at))
            .bind(text(entry.changed_by))
            .bind(text(entry.correlation_id))
            .bind(entry.source.map(|source| source.kind.as_str()))
            .bind(entry.source.as_ref().and_then(MutationSource::detail_str))
            .bind(entry.version)
            .execute(&mut *self.tx)
            .await?;
        }
        Ok(())
    }

    async fn fields_changed_after(
        &mut self,
        record_id: Uuid,
        after: i64,
    ) -> Result<Vec<String>, ObjectError> {
        Ok(sqlx::query_scalar(
            "SELECT DISTINCT field FROM record_history \
             WHERE tenant_id = ?1 AND record_id = ?2 AND version > ?3 \
               AND field IS NOT NULL ORDER BY field",
        )
        .bind(&self.tenant)
        .bind(record_id.to_string())
        .bind(after)
        .fetch_all(&mut *self.tx)
        .await?)
    }

    async fn append_activity(
        &mut self,
        entries: &[RecordActivity],
        unrecorded: Option<&[String]>,
    ) -> Result<(), ObjectError> {
        let unrecorded = unrecorded.map(|fields| encode(&fields)).transpose()?;
        for entry in entries {
            sqlx::query(
                "INSERT INTO record_activity (tenant_id, id, record_id, object_id, kind, version, \
                   changed_at, changed_by, correlation_id, source_kind, source_detail, \
                   unrecorded) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            )
            .bind(&self.tenant)
            .bind(entry.id.to_string())
            .bind(entry.record_id.to_string())
            .bind(entry.object_id.to_string())
            .bind(entry.kind.as_str())
            .bind(entry.version)
            .bind(timestamp(entry.changed_at))
            .bind(text(entry.changed_by))
            .bind(text(entry.correlation_id))
            .bind(entry.source.map(|source| source.kind.as_str()))
            .bind(entry.source.as_ref().and_then(MutationSource::detail_str))
            .bind(&unrecorded)
            .execute(&mut *self.tx)
            .await?;
        }
        Ok(())
    }

    async fn unrecorded_after(
        &mut self,
        record_id: Uuid,
        after: i64,
    ) -> Result<Option<BTreeSet<String>>, ObjectError> {
        let rows: Vec<Option<String>> = sqlx::query_scalar(
            "SELECT unrecorded FROM record_activity \
             WHERE tenant_id = ?1 AND record_id = ?2 AND version > ?3 \
               AND (unrecorded IS NULL OR unrecorded <> '[]')",
        )
        .bind(&self.tenant)
        .bind(record_id.to_string())
        .bind(after)
        .fetch_all(&mut *self.tx)
        .await?;
        let mut fields = BTreeSet::new();
        for row in rows {
            let Some(row) = row else { return Ok(None) };
            fields.extend(
                serde_json::from_str::<Vec<String>>(&row).map_err(|_| ObjectError::Invariant)?,
            );
        }
        Ok(Some(fields))
    }

    async fn record_activity(
        &mut self,
        record_id: Uuid,
        before: Option<(i64, Uuid)>,
        limit: u16,
    ) -> Result<Vec<RecordActivity>, ObjectError> {
        let mut sql: QueryBuilder<Sqlite> = QueryBuilder::new(
            "SELECT id, record_id, object_id, kind, version, changed_at, changed_by, \
             correlation_id, source_kind, source_detail FROM record_activity WHERE tenant_id = ",
        );
        sql.push_bind(self.tenant.clone())
            .push(" AND record_id = ")
            .push_bind(record_id.to_string());
        if let Some((version, id)) = before {
            sql.push(" AND (version < ")
                .push_bind(version)
                .push(" OR (version = ")
                .push_bind(version)
                .push(" AND id < ")
                .push_bind(id.to_string())
                .push("))");
        }
        sql.push(" ORDER BY version DESC, id DESC LIMIT ")
            .push_bind(i64::from(limit) + 1);
        let rows = sql.build().fetch_all(&mut *self.tx).await?;
        rows.iter()
            .map(|row| {
                Ok(RecordActivity {
                    id: uuid(row, "id")?,
                    record_id: uuid(row, "record_id")?,
                    object_id: uuid(row, "object_id")?,
                    kind: parse(ActivityKind::parse(&row.try_get::<String, _>("kind")?))?,
                    version: row.try_get("version")?,
                    changed_at: time(row, "changed_at")?,
                    changed_by: optional_uuid(row, "changed_by")?,
                    correlation_id: optional_uuid(row, "correlation_id")?,
                    source: MutationSource::from_parts(
                        row.try_get::<Option<String>, _>("source_kind")?.as_deref(),
                        row.try_get::<Option<String>, _>("source_detail")?
                            .as_deref(),
                    ),
                })
            })
            .collect()
    }

    async fn record_history(
        &mut self,
        record_id: Uuid,
        before: Option<(DateTime<Utc>, Uuid)>,
        limit: u16,
    ) -> Result<Vec<HistoryEntry>, ObjectError> {
        let mut sql: QueryBuilder<Sqlite> = QueryBuilder::new(
            "SELECT id, record_id, object_id, kind, field, old_value, new_value, changed_at, \
             changed_by, correlation_id, source_kind, source_detail, version FROM record_history \
             WHERE tenant_id = ",
        );
        sql.push_bind(self.tenant.clone())
            .push(" AND record_id = ")
            .push_bind(record_id.to_string());
        if let Some((at, id)) = before {
            sql.push(" AND (changed_at < ")
                .push_bind(timestamp(at))
                .push(" OR (changed_at = ")
                .push_bind(timestamp(at))
                .push(" AND id < ")
                .push_bind(id.to_string())
                .push("))");
        }
        sql.push(" ORDER BY changed_at DESC, id DESC LIMIT ")
            .push_bind(i64::from(limit) + 1);
        let rows = sql.build().fetch_all(&mut *self.tx).await?;
        let json = |row: &SqliteRow, column: &str| -> Result<Option<Value>, ObjectError> {
            row.try_get::<Option<String>, _>(column)?
                .map(|text| serde_json::from_str(&text).map_err(|_| ObjectError::Invariant))
                .transpose()
        };
        rows.iter()
            .map(|row| {
                Ok(HistoryEntry {
                    id: uuid(row, "id")?,
                    record_id: uuid(row, "record_id")?,
                    object_id: uuid(row, "object_id")?,
                    kind: parse(HistoryKind::parse(&row.try_get::<String, _>("kind")?))?,
                    field: row.try_get("field")?,
                    old_value: json(row, "old_value")?,
                    new_value: json(row, "new_value")?,
                    changed_at: time(row, "changed_at")?,
                    changed_by: optional_uuid(row, "changed_by")?,
                    correlation_id: optional_uuid(row, "correlation_id")?,
                    source: MutationSource::from_parts(
                        row.try_get::<Option<String>, _>("source_kind")?.as_deref(),
                        row.try_get::<Option<String>, _>("source_detail")?
                            .as_deref(),
                    ),
                    version: row.try_get("version")?,
                })
            })
            .collect()
    }

    async fn append_change(&mut self, change: &RecordChange) -> Result<i64, ObjectError> {
        let position: i64 = sqlx::query_scalar(
            "INSERT INTO change_counters (tenant_id, last_position) VALUES (?1, 1) \
             ON CONFLICT (tenant_id) DO UPDATE SET last_position = last_position + 1 \
             RETURNING last_position",
        )
        .bind(&self.tenant)
        .fetch_one(&mut *self.tx)
        .await?;
        sqlx::query(
            "INSERT INTO record_changes (tenant_id, position, record_id, object_id, public_id, kind, \
               fields, changed_at, changed_by, correlation_id) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        )
        .bind(&self.tenant)
        .bind(position)
        .bind(change.record_id.to_string())
        .bind(change.object_id.to_string())
        .bind(&change.public_id)
        .bind(change.kind.as_str())
        .bind(encode(&change.fields)?)
        .bind(timestamp(change.changed_at))
        .bind(text(change.changed_by))
        .bind(text(change.correlation_id))
        .execute(&mut *self.tx)
        .await?;
        Ok(position)
    }

    async fn changes(&mut self, after: i64, limit: u16) -> Result<Vec<RecordChange>, ObjectError> {
        let rows = sqlx::query(
            "SELECT position, record_id, object_id, public_id, kind, fields, changed_at, changed_by, \
               correlation_id FROM record_changes WHERE tenant_id = ?1 AND position > ?2 \
             ORDER BY position LIMIT ?3",
        )
        .bind(&self.tenant)
        .bind(after)
        .bind(i64::from(limit))
        .fetch_all(&mut *self.tx)
        .await?;
        rows.iter()
            .map(|row| {
                Ok(RecordChange {
                    position: row.try_get("position")?,
                    record_id: uuid(row, "record_id")?,
                    object_id: uuid(row, "object_id")?,
                    public_id: row.try_get("public_id")?,
                    kind: parse(ChangeKind::parse(&row.try_get::<String, _>("kind")?))?,
                    fields: serde_json::from_str(&row.try_get::<String, _>("fields")?)
                        .map_err(|_| ObjectError::Invariant)?,
                    changed_at: time(row, "changed_at")?,
                    changed_by: optional_uuid(row, "changed_by")?,
                    correlation_id: optional_uuid(row, "correlation_id")?,
                })
            })
            .collect()
    }

    async fn change_bounds(&mut self) -> Result<(i64, i64), ObjectError> {
        let bounds: Option<(i64, i64)> = sqlx::query_as(
            "SELECT last_position, expired_through FROM change_counters WHERE tenant_id = ?1",
        )
        .bind(&self.tenant)
        .fetch_optional(&mut *self.tx)
        .await?;
        Ok(bounds.unwrap_or((0, 0)))
    }

    async fn bump_metadata_version(&mut self) -> Result<i64, ObjectError> {
        Ok(sqlx::query_scalar(
            "INSERT INTO change_counters (tenant_id, metadata_version) VALUES (?1, 1) \
             ON CONFLICT (tenant_id) DO UPDATE \
             SET metadata_version = change_counters.metadata_version + 1 \
             RETURNING metadata_version",
        )
        .bind(&self.tenant)
        .fetch_one(&mut *self.tx)
        .await?)
    }

    async fn metadata_version(&mut self) -> Result<i64, ObjectError> {
        let version: Option<i64> =
            sqlx::query_scalar("SELECT metadata_version FROM change_counters WHERE tenant_id = ?1")
                .bind(&self.tenant)
                .fetch_optional(&mut *self.tx)
                .await?;
        Ok(version.unwrap_or(0))
    }

    async fn expire_changes(&mut self, before: DateTime<Utc>) -> Result<u64, ObjectError> {
        let through: Option<i64> = sqlx::query_scalar(
            "SELECT max(position) FROM record_changes WHERE tenant_id = ?1 AND changed_at < ?2",
        )
        .bind(&self.tenant)
        .bind(timestamp(before))
        .fetch_one(&mut *self.tx)
        .await?;
        let Some(through) = through else {
            return Ok(0);
        };
        let removed =
            sqlx::query("DELETE FROM record_changes WHERE tenant_id = ?1 AND position <= ?2")
                .bind(&self.tenant)
                .bind(through)
                .execute(&mut *self.tx)
                .await?
                .rows_affected();
        // What the expired changes of a replica wrote goes with them.
        sqlx::query("DELETE FROM replica_change_values WHERE tenant_id = ?1 AND position <= ?2")
            .bind(&self.tenant)
            .bind(through)
            .execute(&mut *self.tx)
            .await?;
        sqlx::query(
            "UPDATE change_counters SET expired_through = max(expired_through, ?2) WHERE tenant_id = ?1",
        )
        .bind(&self.tenant)
        .bind(through)
        .execute(&mut *self.tx)
        .await?;
        Ok(removed)
    }

    async fn query_records(&mut self, plan: &RecordPlan) -> Result<Vec<Record>, ObjectError> {
        let Some((with_values, without)) = sql::records_by_pivot(self.tenant_id, plan) else {
            let rendered = sql::records(Dialect::Sqlite, self.tenant_id, plan);
            let rows = self.run_query(&rendered).await?;
            return rows.iter().map(record_from_row).collect();
        };
        let fetch = usize::try_from(plan.fetch).map_err(|_| ObjectError::Invariant)?;
        let mut records = Vec::with_capacity(fetch);
        if let Some(rendered) = with_values {
            for row in self.run_query(&rendered).await? {
                records.push(record_from_row(&row)?);
            }
        }
        // Records without a value sort after every record with one.
        if records.len() < fetch {
            for row in self.run_query(&without).await? {
                if records.len() == fetch {
                    break;
                }
                records.push(record_from_row(&row)?);
            }
        }
        Ok(records)
    }

    async fn query_aggregate(
        &mut self,
        plan: &AggregatePlan,
    ) -> Result<Vec<Vec<Cell>>, ObjectError> {
        let rendered = sql::aggregate(Dialect::Sqlite, self.tenant_id, plan);
        let kinds = plan.output_kinds();
        let rows = self.run_query(&rendered).await?;
        rows.iter()
            .map(|row| {
                kinds
                    .iter()
                    .enumerate()
                    .map(|(index, kind)| {
                        Ok(match kind {
                            CellKind::Text => row
                                .try_get::<Option<String>, _>(index)?
                                .map_or(Cell::Null, Cell::Text),
                            // SQLite may return a whole REAL sum as an integer.
                            CellKind::Number => match row.try_get::<Option<f64>, _>(index) {
                                Ok(value) => value.map_or(Cell::Null, Cell::Number),
                                Err(_) => row
                                    .try_get::<Option<i64>, _>(index)?
                                    .map_or(Cell::Null, |value| Cell::Number(value as f64)),
                            },
                            CellKind::Int => row
                                .try_get::<Option<i64>, _>(index)?
                                .map_or(Cell::Null, Cell::Int),
                            CellKind::Time => match row.try_get::<Option<String>, _>(index)? {
                                None => Cell::Null,
                                Some(text) => Cell::Time(parse(parse_timestamp(&text))?),
                            },
                            CellKind::Uuid => match row.try_get::<Option<String>, _>(index)? {
                                None => Cell::Null,
                                Some(text) => Cell::Uuid(
                                    Uuid::parse_str(&text).map_err(|_| ObjectError::Invariant)?,
                                ),
                            },
                        })
                    })
                    .collect()
            })
            .collect()
    }

    async fn search(
        &mut self,
        plan: &crate::search::SearchPlan,
    ) -> Result<Vec<(Record, i64)>, ObjectError> {
        let rendered = sql::search(Dialect::Sqlite, self.tenant_id, plan);
        let rows = self.run_query(&rendered).await?;
        rows.iter()
            .map(|row| Ok((record_from_row(row)?, row.try_get::<i64, _>("score")?)))
            .collect()
    }

    async fn validation_rules(
        &mut self,
        object_id: Uuid,
    ) -> Result<Vec<ValidationRule>, ObjectError> {
        let rows = sqlx::query(&format!(
            "SELECT {RULE_COLUMNS} FROM validation_rules WHERE tenant_id = ?1 AND object_id = ?2 ORDER BY name"
        ))
        .bind(&self.tenant)
        .bind(object_id.to_string())
        .fetch_all(&mut *self.tx)
        .await?;
        let definitions = rows
            .iter()
            .map(rule_from_row)
            .collect::<Result<_, ObjectError>>()?;
        self.spoken(definitions, LabelBook::rule).await
    }

    async fn all_validation_rules(&mut self) -> Result<Vec<ValidationRule>, ObjectError> {
        let rows = sqlx::query(&format!(
            "SELECT {RULE_COLUMNS} FROM validation_rules WHERE tenant_id = ?1 ORDER BY object_id, name"
        ))
        .bind(&self.tenant)
        .fetch_all(&mut *self.tx)
        .await?;
        let definitions = rows
            .iter()
            .map(rule_from_row)
            .collect::<Result<_, ObjectError>>()?;
        self.spoken(definitions, LabelBook::rule).await
    }

    async fn insert_validation_rule(&mut self, rule: &ValidationRule) -> Result<(), ObjectError> {
        self.spoken.check_writes_source()?;
        sqlx::query(
            "INSERT INTO validation_rules (tenant_id, id, object_id, name, description, condition, message, \
             error_field, active, version, created_at, created_by, updated_at, updated_by, owner_plugin) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
        )
        .bind(&self.tenant)
        .bind(rule.id.to_string())
        .bind(rule.object_id.to_string())
        .bind(&rule.name)
        .bind(&rule.description)
        .bind(&rule.condition)
        .bind(&rule.message)
        .bind(&rule.error_field)
        .bind(rule.active)
        .bind(rule.version)
        .bind(timestamp(rule.created_at))
        .bind(rule.created_by.map(|id| id.to_string()))
        .bind(timestamp(rule.updated_at))
        .bind(rule.updated_by.map(|id| id.to_string()))
        .bind(&rule.owner_plugin)
        .execute(&mut *self.tx)
        .await
        .map_err(|error| {
            if ObjectError::is_unique_violation(&error) {
                ObjectError::Conflict("rules.duplicate_name")
            } else {
                ObjectError::Database(error)
            }
        })?;
        Ok(())
    }

    async fn update_validation_rule(
        &mut self,
        rule: &ValidationRule,
        expected_version: i64,
    ) -> Result<bool, ObjectError> {
        self.spoken.check_writes_source()?;
        let result = sqlx::query(
            "UPDATE validation_rules SET description = ?1, condition = ?2, message = ?3, error_field = ?4, \
             active = ?5, version = ?6, updated_at = ?7, updated_by = ?8 \
             WHERE tenant_id = ?9 AND id = ?10 AND version = ?11",
        )
        .bind(&rule.description)
        .bind(&rule.condition)
        .bind(&rule.message)
        .bind(&rule.error_field)
        .bind(rule.active)
        .bind(rule.version)
        .bind(timestamp(rule.updated_at))
        .bind(rule.updated_by.map(|id| id.to_string()))
        .bind(&self.tenant)
        .bind(rule.id.to_string())
        .bind(expected_version)
        .execute(&mut *self.tx)
        .await?;
        Ok(result.rows_affected() == 1)
    }

    async fn delete_validation_rule(
        &mut self,
        rule_id: Uuid,
        expected_version: i64,
    ) -> Result<bool, ObjectError> {
        let result = sqlx::query(
            "DELETE FROM validation_rules WHERE tenant_id = ?1 AND id = ?2 AND version = ?3",
        )
        .bind(&self.tenant)
        .bind(rule_id.to_string())
        .bind(expected_version)
        .execute(&mut *self.tx)
        .await?;
        Ok(result.rows_affected() == 1)
    }

    async fn quick_actions(
        &mut self,
        object_id: Uuid,
    ) -> Result<Vec<crate::QuickAction>, ObjectError> {
        let rows = sqlx::query(&format!(
            "SELECT {QUICK_ACTION_COLUMNS} {QUICK_ACTION_FROM} \
             WHERE q.tenant_id = ?1 AND q.object_id = ?2 ORDER BY q.position, q.name"
        ))
        .bind(&self.tenant)
        .bind(object_id.to_string())
        .fetch_all(&mut *self.tx)
        .await?;
        let definitions = rows
            .iter()
            .map(quick_action_from_row)
            .collect::<Result<_, ObjectError>>()?;
        self.spoken(definitions, LabelBook::quick_action).await
    }

    async fn quick_actions_targeting(
        &mut self,
        target_object_id: Uuid,
    ) -> Result<Vec<crate::QuickAction>, ObjectError> {
        let rows = sqlx::query(&format!(
            "SELECT {QUICK_ACTION_COLUMNS} {QUICK_ACTION_FROM} \
             WHERE q.tenant_id = ?1 AND q.target_object_id = ?2 \
             ORDER BY q.object_id, q.position, q.name"
        ))
        .bind(&self.tenant)
        .bind(target_object_id.to_string())
        .fetch_all(&mut *self.tx)
        .await?;
        let definitions = rows
            .iter()
            .map(quick_action_from_row)
            .collect::<Result<_, ObjectError>>()?;
        self.spoken(definitions, LabelBook::quick_action).await
    }

    async fn insert_quick_action(
        &mut self,
        action: &crate::QuickAction,
    ) -> Result<(), ObjectError> {
        self.spoken.check_writes_source()?;
        sqlx::query(
            "INSERT INTO quick_actions (tenant_id, id, object_id, name, label, kind, position, \
             target_object_id, target_field, fields, presets, version, created_at, created_by, \
             updated_at, updated_by, offered_when, owner_plugin, message, confirm) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20)",
        )
        .bind(&self.tenant)
        .bind(action.id.to_string())
        .bind(action.object_id.to_string())
        .bind(&action.name)
        .bind(&action.label)
        .bind(action.kind.as_str())
        .bind(action.position)
        .bind(text(action.target_object_id))
        .bind(&action.target_field)
        .bind(encode(&action.fields)?)
        .bind(encode(&action.presets)?)
        .bind(action.version)
        .bind(timestamp(action.created_at))
        .bind(text(action.created_by))
        .bind(timestamp(action.updated_at))
        .bind(text(action.updated_by))
        .bind(offered_when_text(action)?)
        .bind(&action.owner_plugin)
        .bind(message_text(action)?)
        .bind(action.confirm)
        .execute(&mut *self.tx)
        .await
        .map_err(|error| conflict_on_unique(error, "quick_actions.duplicate_name"))?;
        Ok(())
    }

    async fn update_quick_action(
        &mut self,
        action: &crate::QuickAction,
        expected_version: i64,
    ) -> Result<bool, ObjectError> {
        self.spoken.check_writes_source()?;
        let result = sqlx::query(
            "UPDATE quick_actions SET label = ?1, position = ?2, fields = ?3, presets = ?4, \
             version = ?5, updated_at = ?6, updated_by = ?7, offered_when = ?11, \
             message = ?12, confirm = ?13 \
             WHERE tenant_id = ?8 AND id = ?9 AND version = ?10",
        )
        .bind(&action.label)
        .bind(action.position)
        .bind(encode(&action.fields)?)
        .bind(encode(&action.presets)?)
        .bind(action.version)
        .bind(timestamp(action.updated_at))
        .bind(text(action.updated_by))
        .bind(&self.tenant)
        .bind(action.id.to_string())
        .bind(expected_version)
        .bind(offered_when_text(action)?)
        .bind(message_text(action)?)
        .bind(action.confirm)
        .execute(&mut *self.tx)
        .await?;
        Ok(result.rows_affected() == 1)
    }

    async fn workspace_settings(
        &mut self,
    ) -> Result<Option<crate::WorkspaceSettings>, ObjectError> {
        let row = sqlx::query(
            "SELECT time_zone, default_theme, address_lookup_ios, address_lookup_android, \
             address_lookup_web, address_lookup_saved_ios, contacts_export_ios, version, \
             updated_at, updated_by \
             FROM workspace_settings WHERE tenant_id = ?1",
        )
        .bind(&self.tenant)
        .fetch_optional(&mut *self.tx)
        .await?;
        row.map(|row| {
            Ok(crate::WorkspaceSettings {
                time_zone: row.try_get("time_zone")?,
                default_theme: row.try_get("default_theme")?,
                address_lookup: crate::AddressLookup {
                    ios: row.try_get("address_lookup_ios")?,
                    android: row.try_get("address_lookup_android")?,
                    web: row.try_get("address_lookup_web")?,
                    saved_ios: row.try_get("address_lookup_saved_ios")?,
                },
                contacts_export_ios: row.try_get("contacts_export_ios")?,
                version: row.try_get("version")?,
                updated_at: Some(time(&row, "updated_at")?),
                updated_by: optional_uuid(&row, "updated_by")?,
            })
        })
        .transpose()
    }

    async fn put_workspace_settings(
        &mut self,
        settings: &crate::WorkspaceSettings,
        expected_version: i64,
    ) -> Result<bool, ObjectError> {
        let updated_at = settings.updated_at.ok_or(ObjectError::Invariant)?;
        let result = if expected_version == 0 {
            sqlx::query(
                "INSERT INTO workspace_settings \
                 (tenant_id, time_zone, default_theme, address_lookup_ios, \
                 address_lookup_android, address_lookup_web, address_lookup_saved_ios, \
                 contacts_export_ios, version, updated_at, updated_by) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11) ON CONFLICT (tenant_id) DO NOTHING",
            )
            .bind(&self.tenant)
            .bind(settings.time_zone.as_deref())
            .bind(settings.default_theme.as_deref())
            .bind(settings.address_lookup.ios)
            .bind(settings.address_lookup.android)
            .bind(settings.address_lookup.web)
            .bind(settings.address_lookup.saved_ios)
            .bind(settings.contacts_export_ios)
            .bind(settings.version)
            .bind(timestamp(updated_at))
            .bind(text(settings.updated_by))
            .execute(&mut *self.tx)
            .await?
        } else {
            sqlx::query(
                "UPDATE workspace_settings SET time_zone = ?1, default_theme = ?2, \
                 address_lookup_ios = ?3, address_lookup_android = ?4, \
                 address_lookup_web = ?5, address_lookup_saved_ios = ?6, \
                 contacts_export_ios = ?7, version = ?8, updated_at = ?9, updated_by = ?10 \
                 WHERE tenant_id = ?11 AND version = ?12",
            )
            .bind(settings.time_zone.as_deref())
            .bind(settings.default_theme.as_deref())
            .bind(settings.address_lookup.ios)
            .bind(settings.address_lookup.android)
            .bind(settings.address_lookup.web)
            .bind(settings.address_lookup.saved_ios)
            .bind(settings.contacts_export_ios)
            .bind(settings.version)
            .bind(timestamp(updated_at))
            .bind(text(settings.updated_by))
            .bind(&self.tenant)
            .bind(expected_version)
            .execute(&mut *self.tx)
            .await?
        };
        Ok(result.rows_affected() == 1)
    }

    async fn draft_settings(&mut self) -> Result<Option<crate::DraftSettings>, ObjectError> {
        let row = sqlx::query(
            "SELECT expiry_days, version, updated_at, updated_by FROM record_draft_settings \
             WHERE tenant_id = ?1",
        )
        .bind(&self.tenant)
        .fetch_optional(&mut *self.tx)
        .await?;
        row.map(|row| {
            Ok(crate::DraftSettings {
                expiry_days: row.try_get("expiry_days")?,
                version: row.try_get("version")?,
                updated_at: Some(time(&row, "updated_at")?),
                updated_by: optional_uuid(&row, "updated_by")?,
            })
        })
        .transpose()
    }

    async fn put_draft_settings(
        &mut self,
        settings: &crate::DraftSettings,
        expected_version: i64,
    ) -> Result<bool, ObjectError> {
        let updated_at = settings.updated_at.ok_or(ObjectError::Invariant)?;
        let result = if expected_version == 0 {
            sqlx::query(
                "INSERT INTO record_draft_settings (tenant_id, expiry_days, version, updated_at, updated_by) \
                 VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT (tenant_id) DO NOTHING",
            )
            .bind(&self.tenant)
            .bind(settings.expiry_days)
            .bind(settings.version)
            .bind(timestamp(updated_at))
            .bind(text(settings.updated_by))
            .execute(&mut *self.tx)
            .await?
        } else {
            sqlx::query(
                "UPDATE record_draft_settings SET expiry_days = ?1, version = ?2, updated_at = ?3, \
                 updated_by = ?4 WHERE tenant_id = ?5 AND version = ?6",
            )
            .bind(settings.expiry_days)
            .bind(settings.version)
            .bind(timestamp(updated_at))
            .bind(text(settings.updated_by))
            .bind(&self.tenant)
            .bind(expected_version)
            .execute(&mut *self.tx)
            .await?
        };
        Ok(result.rows_affected() == 1)
    }

    async fn delete_quick_action(
        &mut self,
        action_id: Uuid,
        expected_version: i64,
    ) -> Result<bool, ObjectError> {
        let result = sqlx::query(
            "DELETE FROM quick_actions WHERE tenant_id = ?1 AND id = ?2 AND version = ?3",
        )
        .bind(&self.tenant)
        .bind(action_id.to_string())
        .bind(expected_version)
        .execute(&mut *self.tx)
        .await?;
        Ok(result.rows_affected() == 1)
    }

    async fn assistant_settings(
        &mut self,
    ) -> Result<Option<crate::AssistantSettings>, ObjectError> {
        let row = sqlx::query(
            "SELECT enabled, version, updated_at, updated_by FROM assistant_settings \
             WHERE tenant_id = ?1",
        )
        .bind(&self.tenant)
        .fetch_optional(&mut *self.tx)
        .await?;
        row.map(|row| {
            Ok(crate::AssistantSettings {
                enabled: flag(&row, "enabled")?,
                version: row.try_get("version")?,
                updated_at: Some(time(&row, "updated_at")?),
                updated_by: optional_uuid(&row, "updated_by")?,
            })
        })
        .transpose()
    }

    async fn put_assistant_settings(
        &mut self,
        settings: &crate::AssistantSettings,
        expected_version: i64,
    ) -> Result<bool, ObjectError> {
        let updated_at = timestamp(settings.updated_at.unwrap_or_else(Utc::now));
        let result = if expected_version == 0 {
            sqlx::query(
                "INSERT INTO assistant_settings (tenant_id, enabled, version, updated_at, updated_by) \
                 VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT (tenant_id) DO NOTHING",
            )
            .bind(&self.tenant)
            .bind(i64::from(settings.enabled))
            .bind(settings.version)
            .bind(updated_at)
            .bind(text(settings.updated_by))
            .execute(&mut *self.tx)
            .await?
        } else {
            sqlx::query(
                "UPDATE assistant_settings SET enabled = ?1, version = ?2, updated_at = ?3, \
                 updated_by = ?4 WHERE tenant_id = ?5 AND version = ?6",
            )
            .bind(i64::from(settings.enabled))
            .bind(settings.version)
            .bind(updated_at)
            .bind(text(settings.updated_by))
            .bind(&self.tenant)
            .bind(expected_version)
            .execute(&mut *self.tx)
            .await?
        };
        Ok(result.rows_affected() == 1)
    }

    async fn assistant_policies(
        &mut self,
    ) -> Result<Vec<crate::StoredAssistantPolicy>, ObjectError> {
        let rows = sqlx::query(
            "SELECT object_id, exposed, writable, indexable, exclude_name, excluded_field_ids, \
             offered_action_ids, version, updated_at, updated_by \
             FROM assistant_object_policies WHERE tenant_id = ?1 ORDER BY object_id",
        )
        .bind(&self.tenant)
        .fetch_all(&mut *self.tx)
        .await?;
        rows.iter()
            .map(|row| {
                let ids = |column: &str| -> Result<Vec<Uuid>, ObjectError> {
                    serde_json::from_str(&row.try_get::<String, _>(column)?)
                        .map_err(|_| ObjectError::Invariant)
                };
                Ok(crate::StoredAssistantPolicy {
                    object_id: uuid(row, "object_id")?,
                    exposed: flag(row, "exposed")?,
                    writable: flag(row, "writable")?,
                    indexable: flag(row, "indexable")?,
                    exclude_name: flag(row, "exclude_name")?,
                    excluded_field_ids: ids("excluded_field_ids")?,
                    offered_action_ids: ids("offered_action_ids")?,
                    version: row.try_get("version")?,
                    updated_at: time(row, "updated_at")?,
                    updated_by: optional_uuid(row, "updated_by")?,
                })
            })
            .collect()
    }

    async fn put_assistant_policy(
        &mut self,
        policy: &crate::StoredAssistantPolicy,
        expected_version: i64,
    ) -> Result<bool, ObjectError> {
        let excluded = encode(&policy.excluded_field_ids)?;
        let offered = encode(&policy.offered_action_ids)?;
        let result = if expected_version == 0 {
            sqlx::query(
                "INSERT INTO assistant_object_policies (tenant_id, object_id, exposed, writable, \
                 indexable, exclude_name, excluded_field_ids, offered_action_ids, version, \
                 updated_at, updated_by) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11) \
                 ON CONFLICT (tenant_id, object_id) DO NOTHING",
            )
            .bind(&self.tenant)
            .bind(policy.object_id.to_string())
            .bind(i64::from(policy.exposed))
            .bind(i64::from(policy.writable))
            .bind(i64::from(policy.indexable))
            .bind(i64::from(policy.exclude_name))
            .bind(excluded)
            .bind(offered)
            .bind(policy.version)
            .bind(timestamp(policy.updated_at))
            .bind(text(policy.updated_by))
            .execute(&mut *self.tx)
            .await?
        } else {
            sqlx::query(
                "UPDATE assistant_object_policies SET exposed = ?1, writable = ?2, indexable = ?3, \
                 exclude_name = ?4, excluded_field_ids = ?5, offered_action_ids = ?6, version = ?7, \
                 updated_at = ?8, updated_by = ?9 \
                 WHERE tenant_id = ?10 AND object_id = ?11 AND version = ?12",
            )
            .bind(i64::from(policy.exposed))
            .bind(i64::from(policy.writable))
            .bind(i64::from(policy.indexable))
            .bind(i64::from(policy.exclude_name))
            .bind(excluded)
            .bind(offered)
            .bind(policy.version)
            .bind(timestamp(policy.updated_at))
            .bind(text(policy.updated_by))
            .bind(&self.tenant)
            .bind(policy.object_id.to_string())
            .bind(expected_version)
            .execute(&mut *self.tx)
            .await?
        };
        Ok(result.rows_affected() == 1)
    }

    async fn related_actions(
        &mut self,
        object_id: Uuid,
    ) -> Result<Vec<crate::RelatedAction>, ObjectError> {
        let rows = sqlx::query(&format!(
            "SELECT {RELATED_ACTION_COLUMNS} FROM related_actions \
             WHERE tenant_id = ?1 AND object_id = ?2 ORDER BY field_id, name"
        ))
        .bind(&self.tenant)
        .bind(object_id.to_string())
        .fetch_all(&mut *self.tx)
        .await?;
        let definitions = rows
            .iter()
            .map(related_action_from_row)
            .collect::<Result<_, ObjectError>>()?;
        self.spoken(definitions, LabelBook::related_action).await
    }

    async fn put_related_action(
        &mut self,
        action: &crate::RelatedAction,
    ) -> Result<(), ObjectError> {
        self.spoken.check_writes_source()?;
        sqlx::query(
            "INSERT INTO related_actions (tenant_id, id, object_id, field_id, owner_plugin, name, \
             label, fields, presets, offered_to, created_at, updated_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12) \
             ON CONFLICT (tenant_id, id) DO UPDATE SET label = excluded.label, \
             fields = excluded.fields, presets = excluded.presets, \
             offered_to = excluded.offered_to, updated_at = excluded.updated_at",
        )
        .bind(&self.tenant)
        .bind(action.id.to_string())
        .bind(action.object_id.to_string())
        .bind(action.field_id.to_string())
        .bind(&action.owner_plugin)
        .bind(&action.name)
        .bind(&action.label)
        .bind(encode(&action.fields)?)
        .bind(encode(&action.presets)?)
        .bind(encode(&action.offered_to)?)
        .bind(timestamp(action.created_at))
        .bind(timestamp(action.updated_at))
        .execute(&mut *self.tx)
        .await?;
        Ok(())
    }

    async fn delete_related_action(&mut self, id: Uuid) -> Result<(), ObjectError> {
        sqlx::query("DELETE FROM related_actions WHERE tenant_id = ?1 AND id = ?2")
            .bind(&self.tenant)
            .bind(id.to_string())
            .execute(&mut *self.tx)
            .await?;
        Ok(())
    }

    async fn timeline_sources(&mut self) -> Result<Vec<crate::TimelineSource>, ObjectError> {
        let rows = sqlx::query(&format!(
            "SELECT {TIMELINE_COLUMNS} FROM timeline_sources WHERE tenant_id = ?1 ORDER BY object_id"
        ))
        .bind(&self.tenant)
        .fetch_all(&mut *self.tx)
        .await?;
        rows.iter().map(timeline_from_row).collect()
    }

    async fn put_timeline_source(
        &mut self,
        source: &crate::TimelineSource,
    ) -> Result<(), ObjectError> {
        let (kind, field, value) = match &source.open {
            None => (None, None, None),
            Some(crate::TimelineOpen::Upcoming) => (Some("upcoming"), None, None),
            Some(crate::TimelineOpen::FieldEquals { field_id, value }) => (
                Some("field_equals"),
                Some(field_id.to_string()),
                Some(value.clone()),
            ),
        };
        sqlx::query(
            "INSERT INTO timeline_sources (tenant_id, object_id, owner_plugin, through, \
             date_field_id, open_kind, open_field_id, open_value, created_at, updated_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10) \
             ON CONFLICT (tenant_id, object_id) DO UPDATE SET through = excluded.through, \
             date_field_id = excluded.date_field_id, open_kind = excluded.open_kind, \
             open_field_id = excluded.open_field_id, open_value = excluded.open_value, \
             updated_at = excluded.updated_at",
        )
        .bind(&self.tenant)
        .bind(source.object_id.to_string())
        .bind(&source.owner_plugin)
        .bind(encode(&source.through)?)
        .bind(source.date_field_id.to_string())
        .bind(kind)
        .bind(field)
        .bind(value)
        .bind(timestamp(source.created_at))
        .bind(timestamp(source.updated_at))
        .execute(&mut *self.tx)
        .await?;
        Ok(())
    }

    async fn delete_timeline_source(&mut self, object_id: Uuid) -> Result<(), ObjectError> {
        sqlx::query("DELETE FROM timeline_sources WHERE tenant_id = ?1 AND object_id = ?2")
            .bind(&self.tenant)
            .bind(object_id.to_string())
            .execute(&mut *self.tx)
            .await?;
        Ok(())
    }

    async fn automations(
        &mut self,
        object_id: Uuid,
    ) -> Result<Vec<crate::Automation>, ObjectError> {
        let rows = sqlx::query(&format!(
            "SELECT {AUTOMATION_COLUMNS} FROM automations WHERE tenant_id = ?1 AND object_id = ?2 ORDER BY name"
        ))
        .bind(&self.tenant)
        .bind(object_id.to_string())
        .fetch_all(&mut *self.tx)
        .await?;
        rows.iter().map(automation_from_row).collect()
    }

    async fn all_automations(&mut self) -> Result<Vec<crate::Automation>, ObjectError> {
        let rows = sqlx::query(&format!(
            "SELECT {AUTOMATION_COLUMNS} FROM automations WHERE tenant_id = ?1 ORDER BY object_id, name"
        ))
        .bind(&self.tenant)
        .fetch_all(&mut *self.tx)
        .await?;
        rows.iter().map(automation_from_row).collect()
    }

    async fn insert_automation(
        &mut self,
        automation: &crate::Automation,
    ) -> Result<(), ObjectError> {
        sqlx::query(
            "INSERT INTO automations (tenant_id, id, object_id, name, description, trigger, timing, \
             condition, actions, schedule, active, version, created_at, created_by, updated_at, updated_by) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
        )
        .bind(&self.tenant)
        .bind(automation.id.to_string())
        .bind(automation.object_id.to_string())
        .bind(&automation.name)
        .bind(&automation.description)
        .bind(automation.trigger.as_str())
        .bind(automation.timing.as_str())
        .bind(&automation.condition)
        .bind(actions_text(automation)?)
        .bind(schedule_text(automation)?)
        .bind(automation.active)
        .bind(automation.version)
        .bind(timestamp(automation.created_at))
        .bind(automation.created_by.map(|id| id.to_string()))
        .bind(timestamp(automation.updated_at))
        .bind(automation.updated_by.map(|id| id.to_string()))
        .execute(&mut *self.tx)
        .await
        .map_err(|error| {
            if ObjectError::is_unique_violation(&error) {
                ObjectError::Conflict("automations.duplicate_name")
            } else {
                ObjectError::Database(error)
            }
        })?;
        Ok(())
    }

    async fn update_automation(
        &mut self,
        automation: &crate::Automation,
        expected_version: i64,
    ) -> Result<bool, ObjectError> {
        let result = sqlx::query(
            "UPDATE automations SET description = ?1, trigger = ?2, condition = ?3, actions = ?4, \
             schedule = ?5, active = ?6, version = ?7, updated_at = ?8, updated_by = ?9 \
             WHERE tenant_id = ?10 AND id = ?11 AND version = ?12",
        )
        .bind(&automation.description)
        .bind(automation.trigger.as_str())
        .bind(&automation.condition)
        .bind(actions_text(automation)?)
        .bind(schedule_text(automation)?)
        .bind(automation.active)
        .bind(automation.version)
        .bind(timestamp(automation.updated_at))
        .bind(automation.updated_by.map(|id| id.to_string()))
        .bind(&self.tenant)
        .bind(automation.id.to_string())
        .bind(expected_version)
        .execute(&mut *self.tx)
        .await?;
        Ok(result.rows_affected() == 1)
    }

    async fn delete_automation(
        &mut self,
        automation_id: Uuid,
        expected_version: i64,
    ) -> Result<bool, ObjectError> {
        let result = sqlx::query(
            "DELETE FROM automations WHERE tenant_id = ?1 AND id = ?2 AND version = ?3",
        )
        .bind(&self.tenant)
        .bind(automation_id.to_string())
        .bind(expected_version)
        .execute(&mut *self.tx)
        .await?;
        Ok(result.rows_affected() == 1)
    }

    async fn enqueue_job(&mut self, job: &crate::AutomationJob) -> Result<(), ObjectError> {
        if job.scheduled {
            let moved = sqlx::query(
                "UPDATE automation_jobs SET due_at = ?1, event = ?2, actor_id = ?3, correlation_id = ?4, \
                 depth = ?5, updated_at = ?6 WHERE tenant_id = ?7 AND automation_id = ?8 AND record_id = ?9 \
                 AND scheduled AND status = 'pending'",
            )
            .bind(timestamp(job.due_at))
            .bind(job.event.as_str())
            .bind(job.actor_id.to_string())
            .bind(job.correlation_id.to_string())
            .bind(job.depth)
            .bind(timestamp(job.updated_at))
            .bind(&self.tenant)
            .bind(job.automation_id.to_string())
            .bind(job.record_id.to_string())
            .execute(&mut *self.tx)
            .await?;
            if moved.rows_affected() > 0 {
                return Ok(());
            }
        }
        self.write_job(job, None).await.map(|_| ())
    }

    async fn cancel_scheduled_job(
        &mut self,
        automation_id: Uuid,
        record_id: Uuid,
        at: DateTime<Utc>,
    ) -> Result<u64, ObjectError> {
        let result = sqlx::query(
            "UPDATE automation_jobs SET status = 'cancelled', updated_at = ?1 WHERE tenant_id = ?2 \
             AND automation_id = ?3 AND record_id = ?4 AND scheduled AND status = 'pending'",
        )
        .bind(timestamp(at))
        .bind(&self.tenant)
        .bind(automation_id.to_string())
        .bind(record_id.to_string())
        .execute(&mut *self.tx)
        .await?;
        Ok(result.rows_affected())
    }

    async fn job(&mut self, job_id: Uuid) -> Result<Option<crate::AutomationJob>, ObjectError> {
        let row = sqlx::query(&format!(
            "SELECT {JOB_COLUMNS} FROM automation_jobs WHERE tenant_id = ?1 AND id = ?2"
        ))
        .bind(&self.tenant)
        .bind(job_id.to_string())
        .fetch_optional(&mut *self.tx)
        .await?;
        row.as_ref().map(job_from_row).transpose()
    }

    async fn claim_job(
        &mut self,
        job_id: Uuid,
        now: DateTime<Utc>,
        locked_until: DateTime<Utc>,
    ) -> Result<Option<crate::AutomationJob>, ObjectError> {
        let row = sqlx::query(&format!(
            "UPDATE automation_jobs SET status = 'running', attempts = attempts + 1, locked_until = ?1, \
             updated_at = ?2 WHERE tenant_id = ?3 AND id = ?4 AND ((status = 'pending' AND due_at <= ?2) \
             OR (status = 'running' AND locked_until < ?2)) RETURNING {JOB_COLUMNS}"
        ))
        .bind(timestamp(locked_until))
        .bind(timestamp(now))
        .bind(&self.tenant)
        .bind(job_id.to_string())
        .fetch_optional(&mut *self.tx)
        .await?;
        row.as_ref().map(job_from_row).transpose()
    }

    async fn update_job(
        &mut self,
        job: &crate::AutomationJob,
        from: crate::JobStatus,
    ) -> Result<bool, ObjectError> {
        self.write_job(job, Some(from)).await
    }

    async fn automation_jobs(
        &mut self,
        automation_id: Uuid,
        limit: u32,
    ) -> Result<Vec<crate::AutomationJob>, ObjectError> {
        let rows = sqlx::query(&format!(
            "SELECT {JOB_COLUMNS} FROM automation_jobs WHERE tenant_id = ?1 AND automation_id = ?2 \
             ORDER BY created_at DESC, id DESC LIMIT ?3"
        ))
        .bind(&self.tenant)
        .bind(automation_id.to_string())
        .bind(i64::from(limit))
        .fetch_all(&mut *self.tx)
        .await?;
        rows.iter().map(job_from_row).collect()
    }

    async fn due_jobs(&mut self, now: DateTime<Utc>, limit: u32) -> Result<Vec<Uuid>, ObjectError> {
        let ids: Vec<String> = sqlx::query_scalar(
            "SELECT id FROM automation_jobs WHERE tenant_id = ?1 AND ((status = 'pending' AND due_at <= ?2) \
             OR (status = 'running' AND locked_until < ?2)) ORDER BY due_at, id LIMIT ?3",
        )
        .bind(&self.tenant)
        .bind(timestamp(now))
        .bind(i64::from(limit))
        .fetch_all(&mut *self.tx)
        .await?;
        ids.iter()
            .map(|id| Uuid::parse_str(id).map_err(|_| ObjectError::Invariant))
            .collect()
    }

    async fn insert_bulk_job(
        &mut self,
        job: &crate::BulkJob,
        rows: &[crate::BulkRow],
    ) -> Result<(), ObjectError> {
        sqlx::query(
            "INSERT INTO bulk_jobs (tenant_id, id, object, operation, status, total, succeeded, failed, \
             actor_id, correlation_id, locked_until, created_at, updated_at, completed_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
        )
        .bind(&self.tenant)
        .bind(job.id.to_string())
        .bind(&job.object)
        .bind(job.operation.as_str())
        .bind(job.status.as_str())
        .bind(job.total)
        .bind(job.succeeded)
        .bind(job.failed)
        .bind(job.actor_id.to_string())
        .bind(job.correlation_id.to_string())
        .bind(job.locked_until.map(timestamp))
        .bind(timestamp(job.created_at))
        .bind(timestamp(job.updated_at))
        .bind(job.completed_at.map(timestamp))
        .execute(&mut *self.tx)
        .await?;
        for row in rows {
            sqlx::query(
                "INSERT INTO bulk_job_rows (tenant_id, job_id, row_index, input, status, record, errors) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            )
            .bind(&self.tenant)
            .bind(row.job_id.to_string())
            .bind(row.index)
            .bind(row.input.to_string())
            .bind(row.status.as_str())
            .bind(&row.record)
            .bind(row.errors.as_ref().map(Value::to_string))
            .execute(&mut *self.tx)
            .await?;
        }
        Ok(())
    }

    async fn bulk_job(&mut self, job_id: Uuid) -> Result<Option<crate::BulkJob>, ObjectError> {
        let row = sqlx::query(&format!(
            "SELECT {BULK_COLUMNS} FROM bulk_jobs WHERE tenant_id = ?1 AND id = ?2"
        ))
        .bind(&self.tenant)
        .bind(job_id.to_string())
        .fetch_optional(&mut *self.tx)
        .await?;
        row.as_ref().map(bulk_from_row).transpose()
    }

    async fn claim_bulk_job(
        &mut self,
        job_id: Uuid,
        now: DateTime<Utc>,
        locked_until: DateTime<Utc>,
    ) -> Result<Option<crate::BulkJob>, ObjectError> {
        let row = sqlx::query(&format!(
            "UPDATE bulk_jobs SET status = 'running', locked_until = ?1, updated_at = ?2 \
             WHERE tenant_id = ?3 AND id = ?4 AND (status = 'queued' OR (status = 'running' AND locked_until < ?2)) \
             RETURNING {BULK_COLUMNS}"
        ))
        .bind(timestamp(locked_until))
        .bind(timestamp(now))
        .bind(&self.tenant)
        .bind(job_id.to_string())
        .fetch_optional(&mut *self.tx)
        .await?;
        row.as_ref().map(bulk_from_row).transpose()
    }

    async fn update_bulk_job(&mut self, job: &crate::BulkJob) -> Result<bool, ObjectError> {
        let result = sqlx::query(
            "UPDATE bulk_jobs SET status = ?1, locked_until = ?2, updated_at = ?3, completed_at = ?4, \
             succeeded = (SELECT count(*) FROM bulk_job_rows r WHERE r.tenant_id = bulk_jobs.tenant_id \
             AND r.job_id = bulk_jobs.id AND r.status = 'succeeded'), \
             failed = (SELECT count(*) FROM bulk_job_rows r WHERE r.tenant_id = bulk_jobs.tenant_id \
             AND r.job_id = bulk_jobs.id AND r.status = 'failed') \
             WHERE tenant_id = ?5 AND id = ?6 AND status IN ('queued', 'running') \
             AND (?1 = 'aborted' OR status = 'running')",
        )
        .bind(job.status.as_str())
        .bind(job.locked_until.map(timestamp))
        .bind(timestamp(job.updated_at))
        .bind(job.completed_at.map(timestamp))
        .bind(&self.tenant)
        .bind(job.id.to_string())
        .execute(&mut *self.tx)
        .await?;
        Ok(result.rows_affected() == 1)
    }

    async fn bulk_rows(
        &mut self,
        job_id: Uuid,
        status: Option<crate::BulkRowStatus>,
        after: Option<i32>,
        limit: u32,
    ) -> Result<Vec<crate::BulkRow>, ObjectError> {
        let rows = sqlx::query(
            "SELECT job_id, row_index, input, status, record, errors FROM bulk_job_rows \
             WHERE tenant_id = ?1 AND job_id = ?2 AND (?3 IS NULL OR status = ?3) \
             AND row_index > ?4 ORDER BY row_index LIMIT ?5",
        )
        .bind(&self.tenant)
        .bind(job_id.to_string())
        .bind(status.map(crate::BulkRowStatus::as_str))
        .bind(after.unwrap_or(-1))
        .bind(i64::from(limit))
        .fetch_all(&mut *self.tx)
        .await?;
        rows.iter().map(bulk_row_from_row).collect()
    }

    async fn finish_bulk_row(&mut self, row: &crate::BulkRow) -> Result<bool, ObjectError> {
        let result = sqlx::query(
            "UPDATE bulk_job_rows SET status = ?1, record = ?2, errors = ?3 \
             WHERE tenant_id = ?4 AND job_id = ?5 AND row_index = ?6 AND status = 'pending'",
        )
        .bind(row.status.as_str())
        .bind(&row.record)
        .bind(row.errors.as_ref().map(Value::to_string))
        .bind(&self.tenant)
        .bind(row.job_id.to_string())
        .bind(row.index)
        .execute(&mut *self.tx)
        .await?;
        Ok(result.rows_affected() == 1)
    }

    async fn due_bulk_jobs(
        &mut self,
        now: DateTime<Utc>,
        limit: u32,
    ) -> Result<Vec<Uuid>, ObjectError> {
        let ids: Vec<String> = sqlx::query_scalar(
            "SELECT id FROM bulk_jobs WHERE tenant_id = ?1 AND (status = 'queued' \
             OR (status = 'running' AND locked_until < ?2)) ORDER BY updated_at, id LIMIT ?3",
        )
        .bind(&self.tenant)
        .bind(timestamp(now))
        .bind(i64::from(limit))
        .fetch_all(&mut *self.tx)
        .await?;
        ids.iter()
            .map(|id| Uuid::parse_str(id).map_err(|_| ObjectError::Invariant))
            .collect()
    }

    async fn insert_automation_runs(
        &mut self,
        runs: &[crate::AutomationRun],
    ) -> Result<(), ObjectError> {
        for run in runs {
            sqlx::query(
                "INSERT INTO automation_runs (tenant_id, id, automation_id, object_id, record, event, \
                 outcome, detail, saves, ran_at, ran_by, correlation_id) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            )
            .bind(&self.tenant)
            .bind(run.id.to_string())
            .bind(run.automation_id.to_string())
            .bind(run.object_id.to_string())
            .bind(&run.record)
            .bind(run.event.as_str())
            .bind(run.outcome.as_str())
            .bind(&run.detail)
            .bind(run.saves)
            .bind(timestamp(run.ran_at))
            .bind(run.ran_by.map(|id| id.to_string()))
            .bind(run.correlation_id.map(|id| id.to_string()))
            .execute(&mut *self.tx)
            .await?;
        }
        Ok(())
    }

    async fn automation_runs(
        &mut self,
        automation_id: Uuid,
        before: Option<(DateTime<Utc>, Uuid)>,
        limit: u32,
    ) -> Result<Vec<crate::AutomationRun>, ObjectError> {
        let rows = match before {
            Some((ran_at, id)) => {
                sqlx::query(&format!(
                    "SELECT {RUN_COLUMNS} FROM automation_runs WHERE tenant_id = ?1 AND automation_id = ?2 \
                     AND (ran_at < ?3 OR (ran_at = ?3 AND id < ?4)) ORDER BY ran_at DESC, id DESC LIMIT ?5"
                ))
                .bind(&self.tenant)
                .bind(automation_id.to_string())
                .bind(timestamp(ran_at))
                .bind(id.to_string())
                .bind(i64::from(limit))
                .fetch_all(&mut *self.tx)
                .await?
            }
            None => {
                sqlx::query(&format!(
                    "SELECT {RUN_COLUMNS} FROM automation_runs WHERE tenant_id = ?1 AND automation_id = ?2 \
                     ORDER BY ran_at DESC, id DESC LIMIT ?3"
                ))
                .bind(&self.tenant)
                .bind(automation_id.to_string())
                .bind(i64::from(limit))
                .fetch_all(&mut *self.tx)
                .await?
            }
        };
        rows.iter().map(run_from_row).collect()
    }

    async fn expire_automation_runs(&mut self, before: DateTime<Utc>) -> Result<u64, ObjectError> {
        let result =
            sqlx::query("DELETE FROM automation_runs WHERE tenant_id = ?1 AND ran_at < ?2")
                .bind(&self.tenant)
                .bind(timestamp(before))
                .execute(&mut *self.tx)
                .await?;
        Ok(result.rows_affected())
    }

    async fn formulas_indexed(&mut self, object_id: Uuid) -> Result<bool, ObjectError> {
        Ok(sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM formula_index_marks WHERE tenant_id = ?1 AND object_id = ?2)",
        )
        .bind(&self.tenant)
        .bind(object_id.to_string())
        .fetch_one(&mut *self.tx)
        .await?)
    }

    async fn mark_formulas_indexed(&mut self, object_id: Uuid) -> Result<(), ObjectError> {
        sqlx::query(
            "INSERT INTO formula_index_marks (tenant_id, object_id, indexed_at) VALUES (?1, ?2, ?3) \
             ON CONFLICT (tenant_id, object_id) DO UPDATE SET indexed_at = excluded.indexed_at",
        )
        .bind(&self.tenant)
        .bind(object_id.to_string())
        .bind(timestamp(chrono::Utc::now()))
        .execute(&mut *self.tx)
        .await?;
        Ok(())
    }

    async fn record_ids(&mut self, object_id: Uuid) -> Result<Vec<Uuid>, ObjectError> {
        let ids: Vec<String> = sqlx::query_scalar(
            "SELECT id FROM records WHERE tenant_id = ?1 AND object_id = ?2 ORDER BY id",
        )
        .bind(&self.tenant)
        .bind(object_id.to_string())
        .fetch_all(&mut *self.tx)
        .await?;
        ids.iter()
            .map(|id| Uuid::parse_str(id).map_err(|_| ObjectError::Invariant))
            .collect()
    }

    async fn lock_object(&mut self, _object_id: Uuid, _exclusive: bool) -> Result<(), ObjectError> {
        // Workspace transactions begin IMMEDIATE and hold the file's write
        // lock, so they are already serialised.
        Ok(())
    }

    async fn lock_record(&mut self, _record_id: Uuid, _exclusive: bool) -> Result<(), ObjectError> {
        // Serialised by the IMMEDIATE transaction, as above.
        Ok(())
    }

    async fn lock_hierarchy(&mut self, _field_id: Uuid) -> Result<(), ObjectError> {
        // Serialised by the IMMEDIATE transaction, as above.
        Ok(())
    }

    async fn hierarchy_height(
        &mut self,
        field_id: Uuid,
        record_id: Uuid,
        limit: usize,
    ) -> Result<usize, ObjectError> {
        let limit = i64::try_from(limit).map_err(|_| ObjectError::Invariant)?;
        // Bounded by `limit`, so a cycle stored before the field formed a
        // hierarchy still ends.
        let height: i64 = sqlx::query_scalar(
            "WITH RECURSIVE below (id, level) AS ( \
               SELECT record_id, 1 FROM record_references \
                WHERE tenant_id = ?1 AND field_id = ?2 AND target_id = ?3 \
               UNION ALL \
               SELECT rr.record_id, below.level + 1 FROM record_references rr \
                 JOIN below ON rr.target_id = below.id \
                WHERE rr.tenant_id = ?1 AND rr.field_id = ?2 AND below.level < ?4) \
             SELECT coalesce(max(level), 0) FROM below",
        )
        .bind(&self.tenant)
        .bind(field_id.to_string())
        .bind(record_id.to_string())
        .bind(limit)
        .fetch_one(&mut *self.tx)
        .await?;
        usize::try_from(height).map_err(|_| ObjectError::Invariant)
    }

    async fn guarded_field_count(&mut self, object_id: Uuid) -> Result<usize, ObjectError> {
        let count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM field_definitions WHERE tenant_id = ?1 AND object_id = ?2 \
             AND field_type IN ('master_detail', 'rollup') AND status = 'active'",
        )
        .bind(&self.tenant)
        .bind(object_id.to_string())
        .fetch_one(&mut *self.tx)
        .await?;
        usize::try_from(count).map_err(|_| ObjectError::Invariant)
    }

    async fn rollup_value(
        &mut self,
        query: &RollupQuery,
    ) -> Result<Option<IndexValue>, ObjectError> {
        let details = "FROM record_references rr JOIN records d \
             ON d.tenant_id = rr.tenant_id AND d.id = rr.record_id";
        let filter = "rr.tenant_id = ?1 AND rr.field_id = ?2 AND rr.target_id = ?3 \
             AND d.deleted_at IS NULL";
        let (function, field) = match (query.function, query.field) {
            (RollupFunction::Count, _) => {
                let count: i64 =
                    sqlx::query_scalar(&format!("SELECT count(*) {details} WHERE {filter}"))
                        .bind(&self.tenant)
                        .bind(query.relationship_id.to_string())
                        .bind(query.master_id.to_string())
                        .fetch_one(&mut *self.tx)
                        .await?;
                return Ok(Some(IndexValue::Number(count as f64)));
            }
            (_, None) => return Err(ObjectError::Invariant),
            (RollupFunction::Sum, Some(field)) => ("sum", field),
            (RollupFunction::Min, Some(field)) => ("min", field),
            (RollupFunction::Max, Some(field)) => ("max", field),
        };
        let (field_id, time) = field;
        let column = if time { "time_value" } else { "number_value" };
        let sql = format!(
            "SELECT {function}(i.{column}) {details} JOIN record_index i \
             ON i.tenant_id = rr.tenant_id AND i.record_id = rr.record_id AND i.field_id = ?4 \
             WHERE {filter}"
        );
        if time {
            // Times are stored in one fixed-width format, so they order as text.
            let value: Option<String> = sqlx::query_scalar(&sql)
                .bind(&self.tenant)
                .bind(query.relationship_id.to_string())
                .bind(query.master_id.to_string())
                .bind(field_id.to_string())
                .fetch_one(&mut *self.tx)
                .await?;
            return value
                .map(|value| parse(parse_timestamp(&value)).map(IndexValue::Time))
                .transpose();
        }
        let value: Option<f64> = sqlx::query_scalar(&sql)
            .bind(&self.tenant)
            .bind(query.relationship_id.to_string())
            .bind(query.master_id.to_string())
            .bind(field_id.to_string())
            .fetch_one(&mut *self.tx)
            .await?;
        Ok(value.map(IndexValue::Number))
    }

    async fn reports(&mut self) -> Result<Vec<crate::Report>, ObjectError> {
        let rows = sqlx::query(&format!(
            "SELECT {REPORT_COLUMNS} FROM reports WHERE tenant_id = ?1 ORDER BY id"
        ))
        .bind(&self.tenant)
        .fetch_all(&mut *self.tx)
        .await?;
        let definitions = rows
            .iter()
            .map(report_from_row)
            .collect::<Result<_, ObjectError>>()?;
        self.spoken(definitions, LabelBook::report).await
    }

    async fn report(&mut self, id: Uuid) -> Result<Option<crate::Report>, ObjectError> {
        let mut report = sqlx::query(&format!(
            "SELECT {REPORT_COLUMNS} FROM reports WHERE tenant_id = ?1 AND id = ?2"
        ))
        .bind(&self.tenant)
        .bind(id.to_string())
        .fetch_optional(&mut *self.tx)
        .await?
        .as_ref()
        .map(report_from_row)
        .transpose()?;
        if let (Some(report), Some(book)) = (&mut report, self.labels().await?) {
            book.report(report);
        }
        Ok(report)
    }

    async fn insert_report(&mut self, report: &crate::Report) -> Result<(), ObjectError> {
        self.spoken.check_writes_source()?;
        sqlx::query(
            "INSERT INTO reports (tenant_id, id, name, description, query, chart, label_column, \
               value_column, visibility, owner_id, version, created_at, created_by, updated_at, updated_by, \
               owner_plugin, plugin_report, plugin_version, suspended) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19)",
        )
        .bind(&self.tenant)
        .bind(report.id.to_string())
        .bind(&report.name)
        .bind(&report.description)
        .bind(&report.query)
        .bind(report.chart.as_str())
        .bind(&report.label_column)
        .bind(&report.value_column)
        .bind(report.visibility.as_str())
        .bind(report.owner_id.to_string())
        .bind(report.version)
        .bind(timestamp(report.created_at))
        .bind(text(report.created_by))
        .bind(timestamp(report.updated_at))
        .bind(text(report.updated_by))
        .bind(&report.owner_plugin)
        .bind(&report.plugin_report)
        .bind(report.plugin_version)
        .bind(report.suspended)
        .execute(&mut *self.tx)
        .await?;
        Ok(())
    }

    async fn update_report(
        &mut self,
        report: &crate::Report,
        expected_version: i64,
    ) -> Result<bool, ObjectError> {
        self.spoken.check_writes_source()?;
        let updated = sqlx::query(
            "UPDATE reports SET name = ?3, description = ?4, query = ?5, chart = ?6, \
               label_column = ?7, value_column = ?8, visibility = ?9, version = ?10, \
               updated_at = ?11, updated_by = ?12, plugin_version = ?14 \
             WHERE tenant_id = ?1 AND id = ?2 AND version = ?13",
        )
        .bind(&self.tenant)
        .bind(report.id.to_string())
        .bind(&report.name)
        .bind(&report.description)
        .bind(&report.query)
        .bind(report.chart.as_str())
        .bind(&report.label_column)
        .bind(&report.value_column)
        .bind(report.visibility.as_str())
        .bind(report.version)
        .bind(timestamp(report.updated_at))
        .bind(text(report.updated_by))
        .bind(expected_version)
        .bind(report.plugin_version)
        .execute(&mut *self.tx)
        .await?
        .rows_affected();
        Ok(updated == 1)
    }

    async fn app_report_cards(&mut self) -> Result<Vec<crate::AppReportCard>, ObjectError> {
        let rows = sqlx::query(
            "SELECT app_id, report_id, position, added_at, added_by FROM app_report_cards \
             WHERE tenant_id = ?1 ORDER BY app_id, position, report_id",
        )
        .bind(&self.tenant)
        .fetch_all(&mut *self.tx)
        .await?;
        rows.iter()
            .map(|row| {
                Ok(crate::AppReportCard {
                    app_id: row.try_get("app_id")?,
                    report_id: uuid(row, "report_id")?,
                    position: row.try_get("position")?,
                    added_at: time(row, "added_at")?,
                    added_by: optional_uuid(row, "added_by")?,
                })
            })
            .collect()
    }

    async fn insert_app_report_card(
        &mut self,
        card: &crate::AppReportCard,
    ) -> Result<(), ObjectError> {
        sqlx::query(
            "INSERT INTO app_report_cards (tenant_id, app_id, report_id, position, added_at, added_by) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        )
        .bind(&self.tenant)
        .bind(&card.app_id)
        .bind(card.report_id.to_string())
        .bind(card.position)
        .bind(timestamp(card.added_at))
        .bind(text(card.added_by))
        .execute(&mut *self.tx)
        .await
        .map_err(|error| conflict_on_unique(error, "apps.card_exists"))?;
        Ok(())
    }

    async fn delete_app_report_card(
        &mut self,
        app_id: &str,
        report_id: Uuid,
    ) -> Result<bool, ObjectError> {
        let deleted = sqlx::query(
            "DELETE FROM app_report_cards WHERE tenant_id = ?1 AND app_id = ?2 AND report_id = ?3",
        )
        .bind(&self.tenant)
        .bind(app_id)
        .bind(report_id.to_string())
        .execute(&mut *self.tx)
        .await?
        .rows_affected();
        Ok(deleted == 1)
    }

    async fn delete_report_cards(&mut self, report_id: Uuid) -> Result<(), ObjectError> {
        sqlx::query("DELETE FROM app_report_cards WHERE tenant_id = ?1 AND report_id = ?2")
            .bind(&self.tenant)
            .bind(report_id.to_string())
            .execute(&mut *self.tx)
            .await?;
        Ok(())
    }

    async fn dashboard_layout(
        &mut self,
        user_id: Uuid,
        app_id: &str,
    ) -> Result<Option<crate::DashboardLayout>, ObjectError> {
        let row = sqlx::query(
            "SELECT widgets, hidden, updated_at FROM dashboard_layouts \
             WHERE tenant_id = ?1 AND user_id = ?2 AND app_id = ?3",
        )
        .bind(&self.tenant)
        .bind(user_id.to_string())
        .bind(app_id)
        .fetch_optional(&mut *self.tx)
        .await?;
        row.map(|row| {
            let widgets: String = row.try_get("widgets")?;
            let hidden: String = row.try_get("hidden")?;
            Ok(crate::DashboardLayout {
                app_id: app_id.to_owned(),
                widgets: serde_json::from_str(&widgets).map_err(|_| ObjectError::Invariant)?,
                hidden: serde_json::from_str(&hidden).map_err(|_| ObjectError::Invariant)?,
                updated_at: time(&row, "updated_at")?,
            })
        })
        .transpose()
    }

    async fn put_dashboard_layout(
        &mut self,
        user_id: Uuid,
        layout: &crate::DashboardLayout,
    ) -> Result<(), ObjectError> {
        sqlx::query(
            "INSERT INTO dashboard_layouts (tenant_id, user_id, app_id, widgets, hidden, updated_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6) \
             ON CONFLICT (tenant_id, user_id, app_id) DO UPDATE SET \
             widgets = excluded.widgets, hidden = excluded.hidden, updated_at = excluded.updated_at",
        )
        .bind(&self.tenant)
        .bind(user_id.to_string())
        .bind(&layout.app_id)
        .bind(encode(&layout.widgets)?)
        .bind(encode(&layout.hidden)?)
        .bind(timestamp(layout.updated_at))
        .execute(&mut *self.tx)
        .await?;
        Ok(())
    }

    async fn delete_dashboard_layout(
        &mut self,
        user_id: Uuid,
        app_id: &str,
    ) -> Result<bool, ObjectError> {
        let deleted = sqlx::query(
            "DELETE FROM dashboard_layouts WHERE tenant_id = ?1 AND user_id = ?2 AND app_id = ?3",
        )
        .bind(&self.tenant)
        .bind(user_id.to_string())
        .bind(app_id)
        .execute(&mut *self.tx)
        .await?
        .rows_affected();
        Ok(deleted == 1)
    }

    async fn personal_widgets(
        &mut self,
        user_id: Uuid,
        app_id: Option<&str>,
    ) -> Result<Vec<crate::PersonalWidget>, ObjectError> {
        let rows = sqlx::query(
            "SELECT id, app_id, kind, label, query, fields, compare, created_at, updated_at \
             FROM personal_widgets WHERE tenant_id = ?1 AND user_id = ?2 \
             AND (?3 IS NULL OR app_id = ?3) ORDER BY created_at, id",
        )
        .bind(&self.tenant)
        .bind(user_id.to_string())
        .bind(app_id)
        .fetch_all(&mut *self.tx)
        .await?;
        rows.iter().map(sqlite_personal_widget).collect()
    }

    async fn personal_widget(
        &mut self,
        user_id: Uuid,
        id: Uuid,
    ) -> Result<Option<crate::PersonalWidget>, ObjectError> {
        let row = sqlx::query(
            "SELECT id, app_id, kind, label, query, fields, compare, created_at, updated_at \
             FROM personal_widgets WHERE tenant_id = ?1 AND user_id = ?2 AND id = ?3",
        )
        .bind(&self.tenant)
        .bind(user_id.to_string())
        .bind(id.to_string())
        .fetch_optional(&mut *self.tx)
        .await?;
        row.as_ref().map(sqlite_personal_widget).transpose()
    }

    async fn insert_personal_widget(
        &mut self,
        user_id: Uuid,
        widget: &crate::PersonalWidget,
    ) -> Result<(), ObjectError> {
        let compare = widget.compare.as_ref().map(encode).transpose()?;
        sqlx::query(
            "INSERT INTO personal_widgets \
             (tenant_id, id, user_id, app_id, kind, label, query, fields, compare, created_at, updated_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        )
        .bind(&self.tenant)
        .bind(widget.id.to_string())
        .bind(user_id.to_string())
        .bind(&widget.app_id)
        .bind(widget.kind.as_str())
        .bind(&widget.label)
        .bind(&widget.query)
        .bind(encode(&widget.fields)?)
        .bind(compare)
        .bind(timestamp(widget.created_at))
        .bind(timestamp(widget.updated_at))
        .execute(&mut *self.tx)
        .await?;
        Ok(())
    }

    async fn update_personal_widget(
        &mut self,
        user_id: Uuid,
        widget: &crate::PersonalWidget,
    ) -> Result<bool, ObjectError> {
        let compare = widget.compare.as_ref().map(encode).transpose()?;
        let updated = sqlx::query(
            "UPDATE personal_widgets SET kind = ?4, label = ?5, query = ?6, fields = ?7, \
             compare = ?8, updated_at = ?9 WHERE tenant_id = ?1 AND user_id = ?2 AND id = ?3",
        )
        .bind(&self.tenant)
        .bind(user_id.to_string())
        .bind(widget.id.to_string())
        .bind(widget.kind.as_str())
        .bind(&widget.label)
        .bind(&widget.query)
        .bind(encode(&widget.fields)?)
        .bind(compare)
        .bind(timestamp(widget.updated_at))
        .execute(&mut *self.tx)
        .await?
        .rows_affected();
        Ok(updated == 1)
    }

    async fn delete_personal_widget(
        &mut self,
        user_id: Uuid,
        id: Uuid,
    ) -> Result<bool, ObjectError> {
        let deleted = sqlx::query(
            "DELETE FROM personal_widgets WHERE tenant_id = ?1 AND user_id = ?2 AND id = ?3",
        )
        .bind(&self.tenant)
        .bind(user_id.to_string())
        .bind(id.to_string())
        .execute(&mut *self.tx)
        .await?
        .rows_affected();
        Ok(deleted == 1)
    }

    async fn delete_report(
        &mut self,
        id: Uuid,
        expected_version: i64,
    ) -> Result<bool, ObjectError> {
        let deleted =
            sqlx::query("DELETE FROM reports WHERE tenant_id = ?1 AND id = ?2 AND version = ?3")
                .bind(&self.tenant)
                .bind(id.to_string())
                .bind(expected_version)
                .execute(&mut *self.tx)
                .await?
                .rows_affected();
        Ok(deleted == 1)
    }

    async fn set_plugin_reports_suspended(
        &mut self,
        plugin_id: &str,
        suspended: bool,
    ) -> Result<(), ObjectError> {
        sqlx::query("UPDATE reports SET suspended = ?3 WHERE tenant_id = ?1 AND owner_plugin = ?2")
            .bind(&self.tenant)
            .bind(plugin_id)
            .bind(suspended)
            .execute(&mut *self.tx)
            .await?;
        Ok(())
    }

    async fn plugin_report_removed(
        &mut self,
        plugin_id: &str,
        report: &str,
    ) -> Result<bool, ObjectError> {
        let found: i64 = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM plugin_report_removals \
             WHERE tenant_id = ?1 AND plugin_id = ?2 AND report = ?3)",
        )
        .bind(&self.tenant)
        .bind(plugin_id)
        .bind(report)
        .fetch_one(&mut *self.tx)
        .await?;
        Ok(found != 0)
    }

    async fn remove_plugin_report(
        &mut self,
        plugin_id: &str,
        report: &str,
        at: chrono::DateTime<chrono::Utc>,
    ) -> Result<(), ObjectError> {
        sqlx::query(
            "INSERT INTO plugin_report_removals (tenant_id, plugin_id, report, removed_at) \
             VALUES (?1, ?2, ?3, ?4) ON CONFLICT DO NOTHING",
        )
        .bind(&self.tenant)
        .bind(plugin_id)
        .bind(report)
        .bind(timestamp(at))
        .execute(&mut *self.tx)
        .await?;
        Ok(())
    }

    async fn put_allowlist_offers(
        &mut self,
        field_id: Uuid,
        names: &[String],
    ) -> Result<(), ObjectError> {
        let waiting: Vec<String> = sqlx::query_scalar(
            "SELECT object_api_name FROM field_allowlist_offers \
             WHERE tenant_id = ?1 AND field_id = ?2 AND offered_at IS NULL",
        )
        .bind(&self.tenant)
        .bind(field_id.to_string())
        .fetch_all(&mut *self.tx)
        .await?;
        for stale in waiting.iter().filter(|name| !names.contains(name)) {
            sqlx::query(
                "DELETE FROM field_allowlist_offers \
                 WHERE tenant_id = ?1 AND field_id = ?2 AND object_api_name = ?3",
            )
            .bind(&self.tenant)
            .bind(field_id.to_string())
            .bind(stale)
            .execute(&mut *self.tx)
            .await?;
        }
        for name in names {
            sqlx::query(
                "INSERT INTO field_allowlist_offers (tenant_id, field_id, object_api_name) \
                 VALUES (?1, ?2, ?3) ON CONFLICT DO NOTHING",
            )
            .bind(&self.tenant)
            .bind(field_id.to_string())
            .bind(name)
            .execute(&mut *self.tx)
            .await?;
        }
        Ok(())
    }

    async fn object_by_resource(
        &mut self,
        resource: &str,
    ) -> Result<Option<ObjectDefinition>, ObjectError> {
        let id: Option<String> = sqlx::query_scalar(
            "SELECT id FROM object_definitions \
             WHERE tenant_id = ?1 AND resource = ?2 AND status = 'active'",
        )
        .bind(&self.tenant)
        .bind(resource)
        .fetch_optional(&mut *self.tx)
        .await?;
        match id {
            Some(id) => self.object_where("id", id).await,
            None => Ok(None),
        }
    }

    async fn suspended_field(
        &mut self,
        object_id: Uuid,
        api_name: &str,
    ) -> Result<Option<FieldDefinition>, ObjectError> {
        let row = sqlx::query(&format!(
            "SELECT {FIELD_COLUMNS} {FIELD_FROM} \
             WHERE f.tenant_id = ?1 AND f.object_id = ?2 AND f.api_name = ?3 \
               AND f.status = 'active' AND f.suspended = 1"
        ))
        .bind(&self.tenant)
        .bind(object_id.to_string())
        .bind(api_name)
        .fetch_optional(&mut *self.tx)
        .await?;
        let mut field = row.as_ref().map(field_from_row).transpose()?;
        if let (Some(field), Some(book)) = (&mut field, self.labels().await?) {
            book.field(field);
        }
        Ok(field)
    }

    async fn retired_fields(
        &mut self,
        object_id: Uuid,
    ) -> Result<Vec<FieldDefinition>, ObjectError> {
        let rows = sqlx::query(&format!(
            "SELECT {FIELD_COLUMNS} {FIELD_FROM} \
             WHERE f.tenant_id = ?1 AND f.object_id = ?2 AND f.status = 'deleted' \
             ORDER BY f.api_name"
        ))
        .bind(&self.tenant)
        .bind(object_id.to_string())
        .fetch_all(&mut *self.tx)
        .await?;
        let definitions = rows
            .iter()
            .map(field_from_row)
            .collect::<Result<_, ObjectError>>()?;
        self.spoken(definitions, LabelBook::field).await
    }

    async fn scrub_field_values(
        &mut self,
        object: &ObjectDefinition,
        field: &FieldDefinition,
        member: Uuid,
    ) -> Result<(), ObjectError> {
        let name = field.api_name.as_str();
        // The name goes into JSON paths as a quoted label.
        if name.contains(['"', '\\']) {
            return Err(ObjectError::Invariant);
        }
        // ?1 tenant, ?2 object id, ?3 the field, ?4 its path in a set of
        // values, ?5 in a change's or a server copy's values, ?6 and ?7 in
        // a draft, ?8 the object's API name, ?9 the field's id, ?10 the
        // member. Rows of the small replica tables are matched to the
        // object by their record, so the cost follows those tables.
        const OF_OBJECT: &str = "SELECT 1 FROM records AS held WHERE held.tenant_id = ?1 \
             AND held.object_id = ?2 AND held.id = ";
        const DRAFTS: &str = "tenant_id = ?1 AND object = ?8 AND json_valid(document) \
             AND (json_type(document, ?6) IS NOT NULL OR json_type(document, ?7) IS NOT NULL)";
        // The member's unsent changes that go with the field are counted
        // for their next notice, never kept or named (ADR 0036 §5.5): the
        // server's value of each field they changed, and each draft that
        // held a value of it.
        const COUNTED: &str = "INSERT INTO replica_draft_notices \
               (tenant_id, member_id, expired, kept, dropped)";
        const ADDED: &str = "ON CONFLICT (tenant_id, member_id) \
             DO UPDATE SET dropped = dropped + excluded.dropped";
        let statements = [
            "UPDATE records SET data = json_remove(data, ?4) \
             WHERE tenant_id = ?1 AND object_id = ?2 AND json_type(data, ?4) IS NOT NULL"
                .to_owned(),
            // A lookup waiting for a record the device does not hold is
            // remembered by that record's id, with no field: what no
            // lookup the record still holds points at goes.
            format!(
                "DELETE FROM replica_pending_references WHERE tenant_id = ?1 \
                 AND EXISTS ({OF_OBJECT}replica_pending_references.record_id) \
                 AND NOT EXISTS (SELECT 1 FROM records AS source, json_each(source.data) AS kept \
                   WHERE source.tenant_id = ?1 \
                     AND source.id = replica_pending_references.record_id \
                     AND kept.value = replica_pending_references.target_public_id)"
            ),
            format!(
                "{COUNTED} SELECT ?1, ?10, 0, 0, count(*) FROM replica_bases \
                 WHERE tenant_id = ?1 AND field = ?3 \
                   AND EXISTS ({OF_OBJECT}replica_bases.record_id) \
                 HAVING count(*) > 0 {ADDED}"
            ),
            format!(
                "DELETE FROM replica_bases WHERE tenant_id = ?1 AND field = ?3 \
                 AND EXISTS ({OF_OBJECT}replica_bases.record_id)"
            ),
            format!(
                "UPDATE replica_change_values SET change = json_remove(change, ?5) \
                 WHERE tenant_id = ?1 AND json_type(change, ?5) IS NOT NULL \
                 AND EXISTS ({OF_OBJECT}replica_change_values.record_id)"
            ),
            "UPDATE record_changes SET fields = (SELECT json_group_array(named.value) \
               FROM json_each(record_changes.fields) AS named WHERE named.value <> ?3) \
             WHERE tenant_id = ?1 AND object_id = ?2 AND EXISTS (SELECT 1 \
               FROM json_each(record_changes.fields) AS named WHERE named.value = ?3)"
                .to_owned(),
            // What a write changed that history did not record.
            "UPDATE record_activity SET unrecorded = (SELECT json_group_array(named.value) \
               FROM json_each(record_activity.unrecorded) AS named WHERE named.value <> ?3) \
             WHERE tenant_id = ?1 AND object_id = ?2 AND EXISTS (SELECT 1 \
               FROM json_each(record_activity.unrecorded) AS named WHERE named.value = ?3)"
                .to_owned(),
            format!(
                "UPDATE replica_conflicts SET remote = json_remove(remote, ?5) \
                 WHERE tenant_id = ?1 AND json_type(remote, ?5) IS NOT NULL \
                 AND EXISTS ({OF_OBJECT}replica_conflicts.record_id)"
            ),
            "DELETE FROM record_history WHERE tenant_id = ?1 AND object_id = ?2 AND field = ?3"
                .to_owned(),
            // What a lookup held before the record it named was deleted.
            "DELETE FROM record_cleared_lookups WHERE tenant_id = ?1 AND field_id = ?9".to_owned(),
            format!(
                "{COUNTED} SELECT tenant_id, member_id, 0, 0, count(*) FROM replica_drafts \
                 WHERE {DRAFTS} GROUP BY tenant_id, member_id {ADDED}"
            ),
            // A draft's size follows its document; its revision moves so a
            // form holding the older one cannot write the field back.
            format!(
                "UPDATE replica_drafts SET document = json_remove(document, ?6, ?7), \
                   size = length(CAST(json_remove(document, ?6, ?7) AS BLOB)), \
                   revision = revision + 1, writer = 'replica' WHERE {DRAFTS}"
            ),
            // A kept draft that held nothing else holds nothing the member
            // can read or use: it goes, already counted above.
            "DELETE FROM replica_drafts WHERE tenant_id = ?1 AND object = ?8 AND kind = 'kept' \
             AND CASE WHEN json_valid(document) \
               THEN json_type(document, '$.kept.values') = 'object' \
                 AND NOT EXISTS (SELECT 1 FROM json_each(document, '$.kept.values')) \
               ELSE 0 END"
                .to_owned(),
        ];
        for statement in statements {
            sqlx::query(&statement)
                .bind(&self.tenant)
                .bind(object.id.to_string())
                .bind(name)
                .bind(format!("$.\"{name}\""))
                .bind(format!("$.values.\"{name}\""))
                .bind(format!("$.fields.\"{name}\""))
                .bind(format!("$.kept.values.\"{name}\""))
                .bind(&object.api_name)
                .bind(field.id.to_string())
                .bind(member.to_string())
                .execute(&mut *self.tx)
                .await?;
        }
        Ok(())
    }

    async fn unsent_edit_records(&mut self, object_id: Uuid) -> Result<Vec<Uuid>, ObjectError> {
        let rows: Vec<String> = sqlx::query_scalar(
            "SELECT held.id FROM records AS held \
             WHERE held.tenant_id = ?1 AND held.object_id = ?2 \
               AND (EXISTS (SELECT 1 FROM replica_bases AS base \
                      WHERE base.tenant_id = ?1 AND base.record_id = held.id) \
                 OR (held.deleted_at IS NULL AND NOT EXISTS (SELECT 1 \
                      FROM replica_versions AS taken \
                      WHERE taken.tenant_id = ?1 AND taken.record_id = held.id))) \
             ORDER BY held.id",
        )
        .bind(&self.tenant)
        .bind(object_id.to_string())
        .fetch_all(&mut *self.tx)
        .await?;
        rows.iter()
            .map(|id| Uuid::parse_str(id).map_err(|_| ObjectError::Invariant))
            .collect()
    }

    async fn forget_field_edit(&mut self, record_id: Uuid, field: &str) -> Result<(), ObjectError> {
        // The name goes into a JSON path as a quoted label.
        if field.contains(['"', '\\']) {
            return Err(ObjectError::Invariant);
        }
        // ?1 tenant, ?2 the record, ?3 the field, ?4 its path in a change's
        // values.
        let statements = [
            "DELETE FROM replica_bases WHERE tenant_id = ?1 AND record_id = ?2 AND field = ?3",
            // Both columns hold JSON by their tables' own checks.
            "UPDATE replica_change_values SET change = json_remove(change, ?4) \
             WHERE tenant_id = ?1 AND record_id = ?2 AND json_type(change, ?4) IS NOT NULL",
            "UPDATE record_changes SET fields = (SELECT json_group_array(named.value) \
               FROM json_each(record_changes.fields) AS named WHERE named.value <> ?3) \
             WHERE tenant_id = ?1 AND record_id = ?2 AND EXISTS (SELECT 1 \
               FROM json_each(record_changes.fields) AS named WHERE named.value = ?3)",
        ];
        for statement in statements {
            sqlx::query(statement)
                .bind(&self.tenant)
                .bind(record_id.to_string())
                .bind(field)
                .bind(format!("$.values.\"{field}\""))
                .execute(&mut *self.tx)
                .await?;
        }
        Ok(())
    }

    async fn retired_fields_scrubbed(&mut self) -> Result<bool, ObjectError> {
        let done: Option<bool> = sqlx::query_scalar(
            "SELECT retired_fields_scrubbed FROM replica_sync WHERE tenant_id = ?1",
        )
        .bind(&self.tenant)
        .fetch_optional(&mut *self.tx)
        .await?;
        Ok(done.unwrap_or(false))
    }

    async fn set_retired_fields_scrubbed(&mut self) -> Result<(), ObjectError> {
        sqlx::query(
            "INSERT INTO replica_sync (tenant_id, pushed_position, retired_fields_scrubbed) \
             VALUES (?1, 0, 1) ON CONFLICT (tenant_id) DO UPDATE SET retired_fields_scrubbed = 1",
        )
        .bind(&self.tenant)
        .execute(&mut *self.tx)
        .await?;
        Ok(())
    }

    async fn set_extension_fields_suspended(
        &mut self,
        plugin_id: &str,
        suspended: bool,
    ) -> Result<Vec<Uuid>, ObjectError> {
        let prefix = format!("{plugin_id}:");
        let rows: Vec<String> = sqlx::query_scalar(
            "UPDATE field_definitions SET suspended = ?3, version = version + 1, updated_at = ?5 \
             WHERE tenant_id = ?1 AND status = 'active' AND suspended <> ?3 AND origin = 'plugin' \
               AND substr(api_name, 1, length(?4)) = ?4 \
               AND object_id IN (SELECT id FROM object_definitions WHERE tenant_id = ?1 \
                                 AND (owner_plugin IS NULL OR owner_plugin <> ?2)) \
             RETURNING object_id",
        )
        .bind(&self.tenant)
        .bind(plugin_id)
        .bind(suspended)
        .bind(&prefix)
        .bind(timestamp(Utc::now()))
        .fetch_all(&mut *self.tx)
        .await?;
        let mut objects = rows
            .iter()
            .map(|id| Uuid::parse_str(id).map_err(|_| ObjectError::Invariant))
            .collect::<Result<Vec<_>, _>>()?;
        objects.sort_unstable();
        objects.dedup();
        Ok(objects)
    }

    async fn put_plugin_extensions(
        &mut self,
        plugin_id: &str,
        declarations: &Value,
    ) -> Result<(), ObjectError> {
        sqlx::query(
            "INSERT INTO plugin_extensions (tenant_id, plugin_id, declarations, updated_at) \
             VALUES (?1, ?2, ?3, ?4) \
             ON CONFLICT (tenant_id, plugin_id) DO UPDATE SET \
               declarations = excluded.declarations, updated_at = excluded.updated_at",
        )
        .bind(&self.tenant)
        .bind(plugin_id)
        .bind(encode(declarations)?)
        .bind(timestamp(Utc::now()))
        .execute(&mut *self.tx)
        .await?;
        Ok(())
    }

    async fn set_plugin_extensions_suspended(
        &mut self,
        plugin_id: &str,
        suspended: bool,
    ) -> Result<(), ObjectError> {
        sqlx::query(
            "UPDATE plugin_extensions SET suspended = ?3, updated_at = ?4 \
             WHERE tenant_id = ?1 AND plugin_id = ?2",
        )
        .bind(&self.tenant)
        .bind(plugin_id)
        .bind(suspended)
        .bind(timestamp(Utc::now()))
        .execute(&mut *self.tx)
        .await?;
        Ok(())
    }

    async fn plugin_extensions(&mut self) -> Result<Vec<(String, Value, bool)>, ObjectError> {
        let rows: Vec<(String, String, bool)> = sqlx::query_as(
            "SELECT plugin_id, declarations, suspended FROM plugin_extensions \
             WHERE tenant_id = ?1 ORDER BY plugin_id",
        )
        .bind(&self.tenant)
        .fetch_all(&mut *self.tx)
        .await?;
        rows.into_iter()
            .map(|(plugin, declarations, suspended)| {
                serde_json::from_str(&declarations)
                    .map(|declarations| (plugin, declarations, suspended))
                    .map_err(|_| ObjectError::Invariant)
            })
            .collect()
    }

    async fn pending_allowlist_offers(&mut self) -> Result<Vec<(Uuid, Uuid, String)>, ObjectError> {
        let rows: Vec<(String, String, String)> = sqlx::query_as(
            "SELECT f.object_id, o.field_id, o.object_api_name \
             FROM field_allowlist_offers o \
             JOIN field_definitions f ON f.tenant_id = o.tenant_id AND f.id = o.field_id \
             WHERE o.tenant_id = ?1 AND o.offered_at IS NULL \
             ORDER BY o.field_id, o.object_api_name",
        )
        .bind(&self.tenant)
        .fetch_all(&mut *self.tx)
        .await?;
        rows.into_iter()
            .map(|(object, field, name)| {
                match (Uuid::parse_str(&object), Uuid::parse_str(&field)) {
                    (Ok(object), Ok(field)) => Ok((object, field, name)),
                    _ => Err(ObjectError::Invariant),
                }
            })
            .collect()
    }

    async fn mark_allowlist_offered(
        &mut self,
        field_id: Uuid,
        object: &str,
        at: chrono::DateTime<chrono::Utc>,
    ) -> Result<(), ObjectError> {
        sqlx::query(
            "UPDATE field_allowlist_offers SET offered_at = ?4 \
             WHERE tenant_id = ?1 AND field_id = ?2 AND object_api_name = ?3",
        )
        .bind(&self.tenant)
        .bind(field_id.to_string())
        .bind(object)
        .bind(timestamp(at))
        .execute(&mut *self.tx)
        .await?;
        Ok(())
    }

    async fn has_records(&mut self, object_id: Uuid) -> Result<bool, ObjectError> {
        let found: i64 = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM records WHERE tenant_id = ?1 AND object_id = ?2)",
        )
        .bind(&self.tenant)
        .bind(object_id.to_string())
        .fetch_one(&mut *self.tx)
        .await?;
        Ok(found != 0)
    }

    async fn master_links(&mut self) -> Result<Vec<(Uuid, Uuid)>, ObjectError> {
        let rows: Vec<(String, String)> = sqlx::query_as(
            "SELECT object_id, reference_object_id FROM field_definitions \
             WHERE tenant_id = ?1 AND field_type = 'master_detail' AND status = 'active' \
             ORDER BY object_id, id",
        )
        .bind(&self.tenant)
        .fetch_all(&mut *self.tx)
        .await?;
        rows.into_iter()
            .map(|(detail, master)| {
                Ok((
                    Uuid::parse_str(&detail).map_err(|_| ObjectError::Invariant)?,
                    Uuid::parse_str(&master).map_err(|_| ObjectError::Invariant)?,
                ))
            })
            .collect()
    }

    async fn set_deleted_with(
        &mut self,
        record_id: Uuid,
        root: Option<Uuid>,
    ) -> Result<(), ObjectError> {
        sqlx::query("UPDATE records SET deleted_with = ?3 WHERE tenant_id = ?1 AND id = ?2")
            .bind(&self.tenant)
            .bind(record_id.to_string())
            .bind(root.map(|root| root.to_string()))
            .execute(&mut *self.tx)
            .await?;
        Ok(())
    }

    async fn deleted_with(&mut self, root: Uuid) -> Result<Vec<Uuid>, ObjectError> {
        let ids: Vec<String> = sqlx::query_scalar(
            "SELECT id FROM records WHERE tenant_id = ?1 AND deleted_with = ?2 \
             AND deleted_at IS NOT NULL ORDER BY id",
        )
        .bind(&self.tenant)
        .bind(root.to_string())
        .fetch_all(&mut *self.tx)
        .await?;
        ids.iter()
            .map(|id| Uuid::parse_str(id).map_err(|_| ObjectError::Invariant))
            .collect()
    }

    async fn append_evidence(
        &mut self,
        audit: &AuditEvent,
        event: &EventEnvelope,
    ) -> Result<(), ObjectError> {
        append_audit(&mut self.tx, audit).await?;
        append_outbox(&mut self.tx, event).await?;
        Ok(())
    }

    async fn append_audit(&mut self, audit: &AuditEvent) -> Result<(), ObjectError> {
        append_audit(&mut self.tx, audit).await?;
        Ok(())
    }

    async fn purge_candidates(
        &mut self,
        before: DateTime<Utc>,
        after: Option<(DateTime<Utc>, Uuid)>,
        limit: u32,
    ) -> Result<Vec<(Uuid, DateTime<Utc>)>, ObjectError> {
        let (deleted_at, id) = after.unzip();
        let rows: Vec<(String, String)> = sqlx::query_as(
            "SELECT id, deleted_at FROM records WHERE tenant_id = ?1 AND deleted_at IS NOT NULL \
             AND deleted_at < ?2 AND (deleted_at, id) > (?3, ?4) \
             ORDER BY deleted_at, id LIMIT ?5",
        )
        .bind(&self.tenant)
        .bind(timestamp(before))
        .bind(deleted_at.map(timestamp).unwrap_or_default())
        .bind(id.map(|id| id.to_string()).unwrap_or_default())
        .bind(i64::from(limit))
        .fetch_all(&mut *self.tx)
        .await?;
        rows.iter()
            .map(|(id, deleted_at)| {
                let deleted_at = parse_timestamp(deleted_at).ok_or(ObjectError::Invariant)?;
                Ok((id_from(id)?, deleted_at))
            })
            .collect()
    }

    async fn hides_objects(&mut self) -> Result<bool, ObjectError> {
        Ok(sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM object_definitions WHERE tenant_id = ?1 AND suspended)",
        )
        .bind(&self.tenant)
        .fetch_one(&mut *self.tx)
        .await?)
    }

    async fn held_in_bin(&mut self) -> Result<BTreeSet<Uuid>, ObjectError> {
        let ids: Vec<String> = sqlx::query_scalar(&held_in_bin_sql())
            .bind(&self.tenant)
            .fetch_all(&mut *self.tx)
            .await?;
        ids.iter().map(|id| id_from(id)).collect()
    }

    async fn bin_ties(&mut self, ids: &[Uuid]) -> Result<Vec<super::BinTie>, ObjectError> {
        let wanted = serde_json::to_string(ids).map_err(|_| ObjectError::Invariant)?;
        let rows: Vec<(String, Option<String>, bool)> = sqlx::query_as(BIN_TIES)
            .bind(&self.tenant)
            .bind(wanted)
            .fetch_all(&mut *self.tx)
            .await?;
        rows.iter()
            .map(|(record, other, hidden)| {
                Ok(super::BinTie {
                    record: id_from(record)?,
                    other: other.as_deref().map(id_from).transpose()?,
                    hidden: *hidden,
                })
            })
            .collect()
    }

    async fn bin_details(&mut self, ids: &[Uuid]) -> Result<Vec<super::BinDetail>, ObjectError> {
        let wanted = serde_json::to_string(ids).map_err(|_| ObjectError::Invariant)?;
        let rows: Vec<(String, String, String)> = sqlx::query_as(BIN_DETAILS)
            .bind(&self.tenant)
            .bind(wanted)
            .fetch_all(&mut *self.tx)
            .await?;
        rows.iter()
            .map(|(detail, master, deleted_at)| {
                Ok(super::BinDetail {
                    detail: id_from(detail)?,
                    master: id_from(master)?,
                    master_deleted_at: parse_timestamp(deleted_at).ok_or(ObjectError::Invariant)?,
                })
            })
            .collect()
    }

    async fn bin_contents(&mut self, before: DateTime<Utc>) -> Result<Vec<BinEntry>, ObjectError> {
        let rows: Vec<(String, i64, bool, bool, bool)> = sqlx::query_as(&bin_contents_sql())
            .bind(&self.tenant)
            .bind(timestamp(before))
            .fetch_all(&mut *self.tx)
            .await?;
        rows.into_iter()
            .map(|(id, version, kept, active, linked)| {
                Ok(BinEntry {
                    id: id_from(&id)?,
                    version,
                    kept,
                    active,
                    linked,
                })
            })
            .collect()
    }

    async fn bin_page(&mut self, plan: &BinPlan) -> Result<Vec<BinRecord>, ObjectError> {
        let rendered = bin::page(Dialect::Sqlite, self.tenant_id, plan);
        let rows = self.run_query(&rendered).await?;
        rows.iter().map(bin_record).collect()
    }

    async fn bin_types(&mut self, scope: &BinScope) -> Result<Vec<Uuid>, ObjectError> {
        let rendered = bin::types(Dialect::Sqlite, self.tenant_id, scope);
        let rows = self.run_query(&rendered).await?;
        rows.iter().map(|row| uuid(row, "object_id")).collect()
    }

    async fn bin_linked(
        &mut self,
        scope: &BinScope,
        roots: &[Uuid],
    ) -> Result<BTreeMap<Uuid, i64>, ObjectError> {
        let rendered = bin::linked(Dialect::Sqlite, self.tenant_id, scope, roots);
        let rows = self.run_query(&rendered).await?;
        rows.iter()
            .map(|row| Ok((uuid(row, "root")?, row.try_get("records")?)))
            .collect()
    }

    async fn bin_masters(
        &mut self,
        scope: &BinScope,
        details: &[Uuid],
        fields: &[Uuid],
    ) -> Result<Vec<BinMaster>, ObjectError> {
        let rendered = bin::masters(Dialect::Sqlite, self.tenant_id, scope, details, fields);
        let rows = self.run_query(&rendered).await?;
        rows.iter().map(bin_master).collect()
    }

    async fn claim_purge(
        &mut self,
        record_id: Uuid,
        before: Option<DateTime<Utc>>,
    ) -> Result<bool, ObjectError> {
        // The IMMEDIATE transaction holds the database's write lock, so no
        // undelete can commit between this check and the purge.
        let claimed = sqlx::query(
            "UPDATE records SET version = version WHERE tenant_id = ?1 AND id = ?2 \
             AND deleted_at IS NOT NULL AND (?3 IS NULL OR deleted_at < ?3)",
        )
        .bind(&self.tenant)
        .bind(record_id.to_string())
        .bind(before.map(timestamp))
        .execute(&mut *self.tx)
        .await?
        .rows_affected();
        Ok(claimed == 1)
    }

    async fn referencing_all(&mut self, target_id: Uuid) -> Result<Vec<(Uuid, Uuid)>, ObjectError> {
        let rows: Vec<(String, String)> = sqlx::query_as(
            "SELECT field_id, record_id FROM record_references \
             WHERE tenant_id = ?1 AND target_id = ?2 ORDER BY record_id, field_id",
        )
        .bind(&self.tenant)
        .bind(target_id.to_string())
        .fetch_all(&mut *self.tx)
        .await?;
        rows.into_iter()
            .map(|(field, record)| {
                Ok((
                    Uuid::parse_str(&field).map_err(|_| ObjectError::Invariant)?,
                    Uuid::parse_str(&record).map_err(|_| ObjectError::Invariant)?,
                ))
            })
            .collect()
    }

    async fn purge_records(&mut self, ids: &[Uuid]) -> Result<u64, ObjectError> {
        let mut purged = 0;
        let mut gone = Vec::new();
        for record_id in ids {
            let id = record_id.to_string();
            let removed = sqlx::query(
                "DELETE FROM records WHERE tenant_id = ?1 AND id = ?2 AND deleted_at IS NOT NULL",
            )
            .bind(&self.tenant)
            .bind(&id)
            .execute(&mut *self.tx)
            .await?
            .rows_affected();
            if removed == 0 {
                continue;
            }
            purged += removed;
            // Their keys go with the records' history (ADR 0055 §5). The
            // rows stay, as markers.
            let files = sqlx::query_scalar(&format!("{ERASE} AND record_id = ?2 RETURNING id"))
                .bind(&self.tenant)
                .bind(&id)
                .fetch_all(&mut *self.tx)
                .await?;
            self.erase_after_commit(files)?;
            for statement in [
                "DELETE FROM record_references WHERE tenant_id = ?1 AND target_id = ?2",
                "DELETE FROM record_index WHERE tenant_id = ?1 AND record_id = ?2",
                "DELETE FROM record_unique WHERE tenant_id = ?1 AND record_id = ?2",
                "DELETE FROM record_references WHERE tenant_id = ?1 AND record_id = ?2",
                "DELETE FROM record_search_terms WHERE tenant_id = ?1 AND record_id = ?2",
                "DELETE FROM record_shares WHERE tenant_id = ?1 AND record_id = ?2",
                "DELETE FROM record_history WHERE tenant_id = ?1 AND record_id = ?2",
                "DELETE FROM record_activity WHERE tenant_id = ?1 AND record_id = ?2",
                "DELETE FROM refused_files WHERE tenant_id = ?1 AND record_id = ?2",
                "DELETE FROM replica_versions WHERE tenant_id = ?1 AND record_id = ?2",
                "DELETE FROM replica_pending_references WHERE tenant_id = ?1 AND record_id = ?2",
                "DELETE FROM replica_bases WHERE tenant_id = ?1 AND record_id = ?2",
                "DELETE FROM replica_change_values WHERE tenant_id = ?1 AND record_id = ?2",
                "DELETE FROM replica_assistant_marks WHERE tenant_id = ?1 AND record_id = ?2",
                "UPDATE replica_conflicts SET remote = NULL WHERE tenant_id = ?1 AND record_id = ?2",
            ] {
                sqlx::query(statement)
                    .bind(&self.tenant)
                    .bind(&id)
                    .execute(&mut *self.tx)
                    .await?;
            }
            gone.push(id);
        }
        // These are read from end to end for want of an index by record, so
        // once for the whole batch.
        let gone = serde_json::to_string(&gone).map_err(|_| ObjectError::Invariant)?;
        for statement in [
            "DELETE FROM record_changes WHERE tenant_id = ?1 \
             AND record_id IN (SELECT value FROM json_each(?2))",
            "DELETE FROM record_cleared_lookups WHERE tenant_id = ?1 \
             AND (deleted_record_id IN (SELECT value FROM json_each(?2)) \
               OR record_id IN (SELECT value FROM json_each(?2)))",
        ] {
            sqlx::query(statement)
                .bind(&self.tenant)
                .bind(&gone)
                .execute(&mut *self.tx)
                .await?;
        }
        Ok(purged)
    }

    async fn append_event(&mut self, event: &EventEnvelope) -> Result<(), ObjectError> {
        append_outbox(&mut self.tx, event).await?;
        Ok(())
    }

    async fn note_purge(&mut self) -> Result<i64, ObjectError> {
        Ok(sqlx::query_scalar(
            "INSERT INTO change_counters (tenant_id, purges) VALUES (?1, 1) \
             ON CONFLICT (tenant_id) DO UPDATE SET purges = change_counters.purges + 1 \
             RETURNING purges",
        )
        .bind(&self.tenant)
        .fetch_one(&mut *self.tx)
        .await?)
    }

    async fn purge_count(&mut self) -> Result<i64, ObjectError> {
        let count: Option<i64> =
            sqlx::query_scalar("SELECT purges FROM change_counters WHERE tenant_id = ?1")
                .bind(&self.tenant)
                .fetch_optional(&mut *self.tx)
                .await?;
        Ok(count.unwrap_or(0))
    }

    async fn removal_state(&mut self) -> Result<Option<crate::RemovalState>, ObjectError> {
        let row = sqlx::query(
            "SELECT seen_at, removes_from, notice_open FROM recycle_bin_removal \
             WHERE tenant_id = ?1",
        )
        .bind(&self.tenant)
        .fetch_optional(&mut *self.tx)
        .await?;
        row.map(|row| {
            Ok(crate::RemovalState {
                seen_at: time(&row, "seen_at")?,
                removes_from: optional_time(&row, "removes_from")?,
                notice_open: flag(&row, "notice_open")?,
            })
        })
        .transpose()
    }

    async fn put_removal_state(&mut self, state: &crate::RemovalState) -> Result<(), ObjectError> {
        sqlx::query(
            "INSERT INTO recycle_bin_removal (tenant_id, seen_at, removes_from, notice_open) \
             VALUES (?1, ?2, ?3, ?4) \
             ON CONFLICT (tenant_id) DO UPDATE SET seen_at = excluded.seen_at, \
               removes_from = excluded.removes_from, notice_open = excluded.notice_open",
        )
        .bind(&self.tenant)
        .bind(timestamp(state.seen_at))
        .bind(state.removes_from.map(timestamp))
        .bind(i64::from(state.notice_open))
        .execute(&mut *self.tx)
        .await?;
        Ok(())
    }

    async fn removal_bins(
        &mut self,
        before: Option<DateTime<Utc>>,
    ) -> Result<Vec<crate::RemovalBin>, ObjectError> {
        let rows = sqlx::query(&removal_bins_sql())
            .bind(&self.tenant)
            .bind(before.map(timestamp))
            .fetch_all(&mut *self.tx)
            .await?;
        rows.iter()
            .map(|row| {
                Ok(crate::RemovalBin {
                    object: row.try_get("api_name")?,
                    plural_label: row.try_get("plural_label")?,
                    records: row.try_get("records")?,
                    restorable: row.try_get("restorable")?,
                })
            })
            .collect()
    }

    async fn put_cleared_lookup(
        &mut self,
        lookup: &crate::recycle_bin::ClearedLookup,
    ) -> Result<(), ObjectError> {
        sqlx::query(
            "INSERT INTO record_cleared_lookups (tenant_id, deleted_record_id, record_id, field_id, \
               value, cleared_version, changed, cleared_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8) \
             ON CONFLICT (tenant_id, deleted_record_id, record_id, field_id) DO UPDATE \
             SET value = excluded.value, cleared_version = excluded.cleared_version, \
                 changed = excluded.changed, cleared_at = excluded.cleared_at",
        )
        .bind(&self.tenant)
        .bind(lookup.deleted_record_id.to_string())
        .bind(lookup.record_id.to_string())
        .bind(lookup.field_id.to_string())
        .bind(encode(&lookup.value)?)
        .bind(lookup.cleared_version)
        .bind(i64::from(lookup.changed))
        .bind(timestamp(lookup.cleared_at))
        .execute(&mut *self.tx)
        .await?;
        Ok(())
    }

    async fn cleared_lookups(
        &mut self,
        deleted_record_id: Uuid,
    ) -> Result<Vec<crate::recycle_bin::ClearedLookup>, ObjectError> {
        let rows = sqlx::query(
            "SELECT record_id, field_id, value, cleared_version, changed, cleared_at \
             FROM record_cleared_lookups WHERE tenant_id = ?1 AND deleted_record_id = ?2 \
             ORDER BY record_id, field_id",
        )
        .bind(&self.tenant)
        .bind(deleted_record_id.to_string())
        .fetch_all(&mut *self.tx)
        .await?;
        rows.iter()
            .map(|row| {
                Ok(crate::recycle_bin::ClearedLookup {
                    deleted_record_id,
                    record_id: uuid(row, "record_id")?,
                    field_id: uuid(row, "field_id")?,
                    value: serde_json::from_str(&row.try_get::<String, _>("value")?)
                        .map_err(|_| ObjectError::Invariant)?,
                    cleared_version: row.try_get("cleared_version")?,
                    changed: flag(row, "changed")?,
                    cleared_at: time(row, "cleared_at")?,
                })
            })
            .collect()
    }

    async fn forget_cleared_lookups(&mut self, deleted_record_id: Uuid) -> Result<(), ObjectError> {
        sqlx::query(
            "DELETE FROM record_cleared_lookups WHERE tenant_id = ?1 AND deleted_record_id = ?2",
        )
        .bind(&self.tenant)
        .bind(deleted_record_id.to_string())
        .execute(&mut *self.tx)
        .await?;
        Ok(())
    }

    async fn mark_cleared_lookups_changed(
        &mut self,
        record_id: Uuid,
        field_ids: &[Uuid],
    ) -> Result<(), ObjectError> {
        for field_id in field_ids {
            sqlx::query(
                "UPDATE record_cleared_lookups SET changed = 1 WHERE tenant_id = ?1 \
                 AND record_id = ?2 AND field_id = ?3 AND changed = 0",
            )
            .bind(&self.tenant)
            .bind(record_id.to_string())
            .bind(field_id.to_string())
            .execute(&mut *self.tx)
            .await?;
        }
        Ok(())
    }

    async fn remote_version(
        &mut self,
        record_id: Uuid,
    ) -> Result<Option<RemoteVersion>, ObjectError> {
        let row: Option<(i64, bool, i64)> = sqlx::query_as(
            "SELECT version, deleted, through_position FROM replica_versions \
             WHERE tenant_id = ?1 AND record_id = ?2",
        )
        .bind(&self.tenant)
        .bind(record_id.to_string())
        .fetch_optional(&mut *self.tx)
        .await?;
        Ok(row.map(|(version, deleted, through)| RemoteVersion {
            version,
            deleted,
            through,
        }))
    }

    async fn set_remote_version(
        &mut self,
        record_id: Uuid,
        remote: RemoteVersion,
    ) -> Result<(), ObjectError> {
        sqlx::query(
            "INSERT INTO replica_versions (tenant_id, record_id, version, deleted, through_position) \
             VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT (tenant_id, record_id) \
             DO UPDATE SET version = excluded.version, deleted = excluded.deleted, \
             through_position = excluded.through_position",
        )
        .bind(&self.tenant)
        .bind(record_id.to_string())
        .bind(remote.version)
        .bind(remote.deleted)
        .bind(remote.through)
        .execute(&mut *self.tx)
        .await?;
        Ok(())
    }

    async fn remember_base(
        &mut self,
        record_id: Uuid,
        field: &str,
        value: &Value,
    ) -> Result<(), ObjectError> {
        sqlx::query(
            "INSERT INTO replica_bases (tenant_id, record_id, field, value) VALUES (?1, ?2, ?3, ?4) \
             ON CONFLICT DO NOTHING",
        )
        .bind(&self.tenant)
        .bind(record_id.to_string())
        .bind(field)
        .bind(value.to_string())
        .execute(&mut *self.tx)
        .await?;
        Ok(())
    }

    async fn replica_bases(
        &mut self,
        record_id: Uuid,
    ) -> Result<BTreeMap<String, Value>, ObjectError> {
        let rows: Vec<(String, String)> = sqlx::query_as(
            "SELECT field, value FROM replica_bases WHERE tenant_id = ?1 AND record_id = ?2",
        )
        .bind(&self.tenant)
        .bind(record_id.to_string())
        .fetch_all(&mut *self.tx)
        .await?;
        rows.into_iter()
            .map(|(field, value)| {
                serde_json::from_str(&value)
                    .map(|value| (field, value))
                    .map_err(|_| ObjectError::Invariant)
            })
            .collect()
    }

    async fn clear_replica_bases(&mut self, record_id: Uuid) -> Result<(), ObjectError> {
        sqlx::query("DELETE FROM replica_bases WHERE tenant_id = ?1 AND record_id = ?2")
            .bind(&self.tenant)
            .bind(record_id.to_string())
            .execute(&mut *self.tx)
            .await?;
        Ok(())
    }

    async fn local_drafts(&mut self, member: Uuid) -> Result<Vec<crate::LocalDraft>, ObjectError> {
        let rows = sqlx::query(
            "SELECT draft_id, draft_key, kind, object, changed_at_ms, revision, writer, size, \
             document FROM replica_drafts WHERE tenant_id = ?1 AND member_id = ?2 \
             ORDER BY changed_at_ms DESC, draft_id",
        )
        .bind(&self.tenant)
        .bind(member.to_string())
        .fetch_all(&mut *self.tx)
        .await?;
        rows.iter().map(local_draft_row).collect()
    }

    async fn local_draft(
        &mut self,
        member: Uuid,
        id: Uuid,
    ) -> Result<Option<crate::LocalDraft>, ObjectError> {
        let row = sqlx::query(
            "SELECT draft_id, draft_key, kind, object, changed_at_ms, revision, writer, size, \
             document FROM replica_drafts WHERE tenant_id = ?1 AND member_id = ?2 \
             AND draft_id = ?3",
        )
        .bind(&self.tenant)
        .bind(member.to_string())
        .bind(id.to_string())
        .fetch_optional(&mut *self.tx)
        .await?;
        row.as_ref().map(local_draft_row).transpose()
    }

    async fn kept_local_draft(
        &mut self,
        member: Uuid,
        key: &str,
        local_record: Uuid,
    ) -> Result<Option<crate::LocalDraft>, ObjectError> {
        // A document that is not JSON reads as recording no local record
        // (CASE, unlike AND, is evaluated in order), so it fails to parse
        // below rather than failing the query.
        let row = sqlx::query(
            "SELECT draft_id, draft_key, kind, object, changed_at_ms, revision, writer, size, \
             document FROM ( \
               SELECT *, CASE WHEN json_valid(document) \
                 THEN json_extract(document, '$.kept.local_record') END AS local_record \
               FROM replica_drafts WHERE tenant_id = ?1 AND member_id = ?2 \
               AND draft_key = ?3 AND kind = 'kept') \
             WHERE local_record = ?4 OR local_record IS NULL \
             ORDER BY local_record IS NULL, changed_at_ms DESC LIMIT 1",
        )
        .bind(&self.tenant)
        .bind(member.to_string())
        .bind(key)
        .bind(local_record.to_string())
        .fetch_optional(&mut *self.tx)
        .await?;
        row.as_ref().map(local_draft_row).transpose()
    }

    async fn count_local_form_drafts(&mut self, member: Uuid) -> Result<i64, ObjectError> {
        Ok(sqlx::query_scalar(
            "SELECT count(*) FROM replica_drafts WHERE tenant_id = ?1 AND member_id = ?2 \
             AND kind <> 'kept'",
        )
        .bind(&self.tenant)
        .bind(member.to_string())
        .fetch_one(&mut *self.tx)
        .await?)
    }

    async fn put_local_draft(
        &mut self,
        member: Uuid,
        draft: &crate::LocalDraft,
        expected_revision: i64,
    ) -> Result<bool, ObjectError> {
        let document = draft.document.to_string();
        // One statement writes the whole row: a new id inserts, an existing
        // one updates only at the revision the writer read.
        let written = sqlx::query(
            "INSERT INTO replica_drafts (tenant_id, member_id, draft_id, draft_key, kind, object, \
             changed_at_ms, revision, writer, size, document) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11) \
             ON CONFLICT (tenant_id, member_id, draft_id) DO UPDATE SET \
             draft_key = excluded.draft_key, kind = excluded.kind, object = excluded.object, \
             changed_at_ms = excluded.changed_at_ms, revision = excluded.revision, \
             writer = excluded.writer, size = excluded.size, document = excluded.document \
             WHERE replica_drafts.revision = ?12",
        )
        .bind(&self.tenant)
        .bind(member.to_string())
        .bind(draft.id.to_string())
        .bind(&draft.key)
        .bind(&draft.kind)
        .bind(&draft.object)
        .bind(draft.changed_at)
        .bind(draft.revision)
        .bind(&draft.writer)
        .bind(draft.size)
        .bind(document)
        .bind(expected_revision)
        .execute(&mut *self.tx)
        .await?
        .rows_affected();
        Ok(written == 1)
    }

    async fn delete_local_drafts(
        &mut self,
        member: Uuid,
        scope: crate::local_drafts::DraftScope<'_>,
    ) -> Result<u64, ObjectError> {
        use crate::local_drafts::DraftScope;
        let member = member.to_string();
        let query = match scope {
            DraftScope::One(id) => sqlx::query(
                "DELETE FROM replica_drafts WHERE tenant_id = ?1 AND member_id = ?2 \
                 AND draft_id = ?3",
            )
            .bind(&self.tenant)
            .bind(member)
            .bind(id.to_string()),
            DraftScope::Key(key) => sqlx::query(
                "DELETE FROM replica_drafts WHERE tenant_id = ?1 AND member_id = ?2 \
                 AND draft_key = ?3",
            )
            .bind(&self.tenant)
            .bind(member)
            .bind(key.to_owned()),
            DraftScope::ChangedBefore(at) => sqlx::query(
                "DELETE FROM replica_drafts WHERE tenant_id = ?1 AND member_id = ?2 \
                 AND changed_at_ms <= ?3",
            )
            .bind(&self.tenant)
            .bind(member)
            .bind(at),
            DraftScope::All => {
                sqlx::query("DELETE FROM replica_drafts WHERE tenant_id = ?1 AND member_id = ?2")
                    .bind(&self.tenant)
                    .bind(member)
            }
        };
        Ok(query.execute(&mut *self.tx).await?.rows_affected())
    }

    async fn add_local_draft_notices(
        &mut self,
        member: Uuid,
        notices: crate::LocalDraftNotices,
    ) -> Result<(), ObjectError> {
        sqlx::query(
            "INSERT INTO replica_draft_notices \
               (tenant_id, member_id, expired, kept, dropped, returned, unrestored) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) ON CONFLICT (tenant_id, member_id) DO UPDATE SET \
             expired = expired + excluded.expired, kept = kept + excluded.kept, \
             dropped = dropped + excluded.dropped, returned = returned + excluded.returned, \
             unrestored = unrestored + excluded.unrestored",
        )
        .bind(&self.tenant)
        .bind(member.to_string())
        .bind(notices.expired)
        .bind(notices.kept)
        .bind(notices.dropped)
        .bind(notices.returned)
        .bind(notices.unrestored)
        .execute(&mut *self.tx)
        .await?;
        Ok(())
    }

    async fn local_draft_notices(
        &mut self,
        member: Uuid,
    ) -> Result<crate::LocalDraftNotices, ObjectError> {
        let found: Option<(i64, i64, i64, i64, i64)> = sqlx::query_as(
            "SELECT expired, kept, dropped, returned, unrestored FROM replica_draft_notices \
             WHERE tenant_id = ?1 AND member_id = ?2",
        )
        .bind(&self.tenant)
        .bind(member.to_string())
        .fetch_optional(&mut *self.tx)
        .await?;
        let (expired, kept, dropped, returned, unrestored) = found.unwrap_or_default();
        Ok(crate::LocalDraftNotices {
            expired,
            kept,
            dropped,
            returned,
            unrestored,
        })
    }

    async fn acknowledge_local_draft_notices(
        &mut self,
        member: Uuid,
        seen: crate::LocalDraftNotices,
    ) -> Result<(), ObjectError> {
        sqlx::query(
            "UPDATE replica_draft_notices SET expired = max(expired - ?3, 0), \
             kept = max(kept - ?4, 0), dropped = max(dropped - ?5, 0), \
             returned = max(returned - ?6, 0), unrestored = max(unrestored - ?7, 0) \
             WHERE tenant_id = ?1 AND member_id = ?2",
        )
        .bind(&self.tenant)
        .bind(member.to_string())
        .bind(seen.expired.max(0))
        .bind(seen.kept.max(0))
        .bind(seen.dropped.max(0))
        .bind(seen.returned.max(0))
        .bind(seen.unrestored.max(0))
        .execute(&mut *self.tx)
        .await?;
        if seen.returned > 0 {
            // The records handed back are told of: one handed back again
            // from now on is counted again.
            sqlx::query(
                "UPDATE replica_drafts SET document = json_remove(document, '$.kept.counted'), \
                   size = length(CAST(json_remove(document, '$.kept.counted') AS BLOB)) \
                 WHERE tenant_id = ?1 AND member_id = ?2 AND kind = 'kept' \
                   AND CASE WHEN json_valid(document) \
                     THEN json_type(document, '$.kept.counted') IS NOT NULL ELSE 0 END",
            )
            .bind(&self.tenant)
            .bind(member.to_string())
            .execute(&mut *self.tx)
            .await?;
        }
        sqlx::query(
            "DELETE FROM replica_draft_notices WHERE tenant_id = ?1 AND member_id = ?2 \
             AND expired = 0 AND kept = 0 AND dropped = 0 AND returned = 0 AND unrestored = 0",
        )
        .bind(&self.tenant)
        .bind(member.to_string())
        .execute(&mut *self.tx)
        .await?;
        Ok(())
    }

    async fn clamp_local_drafts(&mut self, member: Uuid, now_ms: i64) -> Result<u64, ObjectError> {
        let moved = sqlx::query(
            "UPDATE replica_drafts SET changed_at_ms = ?3 \
             WHERE tenant_id = ?1 AND member_id = ?2 AND changed_at_ms > ?3",
        )
        .bind(&self.tenant)
        .bind(member.to_string())
        .bind(now_ms.max(0))
        .execute(&mut *self.tx)
        .await?;
        Ok(moved.rows_affected())
    }

    async fn sync_positions(&mut self) -> Result<SyncPositions, ObjectError> {
        let row: Option<(i64, Option<i64>, Option<i64>)> = sqlx::query_as(
            "SELECT pushed_position, pulled_position, metadata_version FROM replica_sync \
             WHERE tenant_id = ?1",
        )
        .bind(&self.tenant)
        .fetch_optional(&mut *self.tx)
        .await?;
        Ok(row.map_or_else(
            SyncPositions::default,
            |(pushed, pulled, metadata_version)| SyncPositions {
                pushed,
                pulled,
                metadata_version,
            },
        ))
    }

    async fn set_sync_positions(&mut self, positions: SyncPositions) -> Result<(), ObjectError> {
        sqlx::query(
            "INSERT INTO replica_sync (tenant_id, pushed_position, pulled_position, metadata_version) \
             VALUES (?1, ?2, ?3, ?4) ON CONFLICT (tenant_id) DO UPDATE SET \
             pushed_position = excluded.pushed_position, \
             pulled_position = excluded.pulled_position, \
             metadata_version = excluded.metadata_version",
        )
        .bind(&self.tenant)
        .bind(positions.pushed)
        .bind(positions.pulled)
        .bind(positions.metadata_version)
        .execute(&mut *self.tx)
        .await?;
        Ok(())
    }

    async fn definitions_access(&mut self) -> Result<crate::DefinitionsAccess, ObjectError> {
        let row: Option<(Option<String>, Option<String>)> = sqlx::query_as(
            "SELECT definitions_server_access, definitions_caller_access FROM replica_sync \
             WHERE tenant_id = ?1",
        )
        .bind(&self.tenant)
        .fetch_optional(&mut *self.tx)
        .await?;
        Ok(
            row.map_or_else(crate::DefinitionsAccess::default, |(server, caller)| {
                crate::DefinitionsAccess { server, caller }
            }),
        )
    }

    async fn set_definitions_access(
        &mut self,
        access: &crate::DefinitionsAccess,
    ) -> Result<(), ObjectError> {
        sqlx::query(
            "INSERT INTO replica_sync \
               (tenant_id, pushed_position, definitions_server_access, definitions_caller_access) \
             VALUES (?1, 0, ?2, ?3) ON CONFLICT (tenant_id) DO UPDATE SET \
             definitions_server_access = excluded.definitions_server_access, \
             definitions_caller_access = excluded.definitions_caller_access",
        )
        .bind(&self.tenant)
        .bind(&access.server)
        .bind(&access.caller)
        .execute(&mut *self.tx)
        .await?;
        Ok(())
    }

    async fn set_record_load(&mut self, object_id: Uuid, pending: bool) -> Result<(), ObjectError> {
        let statement = if pending {
            "INSERT INTO replica_record_loads (tenant_id, object_id) VALUES (?1, ?2) \
             ON CONFLICT (tenant_id, object_id) DO NOTHING"
        } else {
            "DELETE FROM replica_record_loads WHERE tenant_id = ?1 AND object_id = ?2"
        };
        sqlx::query(statement)
            .bind(&self.tenant)
            .bind(object_id.to_string())
            .execute(&mut *self.tx)
            .await?;
        Ok(())
    }

    async fn record_loads(&mut self) -> Result<Vec<Uuid>, ObjectError> {
        let rows: Vec<(String,)> = sqlx::query_as(
            "SELECT object_id FROM replica_record_loads WHERE tenant_id = ?1 ORDER BY object_id",
        )
        .bind(&self.tenant)
        .fetch_all(&mut *self.tx)
        .await?;
        rows.into_iter()
            .map(|(id,)| Uuid::parse_str(&id).map_err(|_| ObjectError::Invariant))
            .collect()
    }

    async fn replica_lease(&mut self) -> Result<ReplicaLease, ObjectError> {
        type Row = (
            Option<i64>,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<i64>,
        );
        let row: Option<Row> = sqlx::query_as(
            "SELECT offline_limit_seconds, last_contact_at, clock_seen_at, contact_boot, \
               contact_since_boot_ms FROM replica_sync WHERE tenant_id = ?1",
        )
        .bind(&self.tenant)
        .fetch_optional(&mut *self.tx)
        .await?;
        let Some((offline_limit_seconds, last_contact_at, clock_seen_at, boot, since_boot)) = row
        else {
            return Ok(ReplicaLease::default());
        };
        let contact_trusted = match (boot, since_boot) {
            (Some(boot), Some(millis)) => Some(crate::TrustedInstant {
                boot,
                since_boot: std::time::Duration::from_millis(
                    u64::try_from(millis).map_err(|_| ObjectError::Invariant)?,
                ),
            }),
            _ => None,
        };
        let time = |value: Option<String>| {
            value
                .map(|value| parse(parse_timestamp(&value)))
                .transpose()
        };
        Ok(ReplicaLease {
            offline_limit_seconds,
            last_contact_at: time(last_contact_at)?,
            clock_seen_at: time(clock_seen_at)?,
            contact_trusted,
        })
    }

    async fn set_replica_lease(&mut self, lease: ReplicaLease) -> Result<(), ObjectError> {
        sqlx::query(
            "INSERT INTO replica_sync (tenant_id, pushed_position, offline_limit_seconds, \
               last_contact_at, clock_seen_at, contact_boot, contact_since_boot_ms) \
             VALUES (?1, 0, ?2, ?3, ?4, ?5, ?6) ON CONFLICT (tenant_id) DO UPDATE SET \
             offline_limit_seconds = excluded.offline_limit_seconds, \
             last_contact_at = excluded.last_contact_at, \
             clock_seen_at = excluded.clock_seen_at, \
             contact_boot = excluded.contact_boot, \
             contact_since_boot_ms = excluded.contact_since_boot_ms",
        )
        .bind(&self.tenant)
        .bind(lease.offline_limit_seconds)
        .bind(lease.last_contact_at.map(timestamp))
        .bind(lease.clock_seen_at.map(timestamp))
        .bind(
            lease
                .contact_trusted
                .as_ref()
                .map(|trusted| trusted.boot.clone()),
        )
        .bind(
            lease
                .contact_trusted
                .as_ref()
                .map(|trusted| i64::try_from(trusted.since_boot.as_millis()).unwrap_or(i64::MAX)),
        )
        .execute(&mut *self.tx)
        .await?;
        Ok(())
    }

    async fn replica_directory(&mut self) -> Result<ReplicaDirectory, ObjectError> {
        let mut directory = ReplicaDirectory::default();
        let members: Vec<(String, String)> =
            sqlx::query_as("SELECT user_id, name FROM replica_members WHERE tenant_id = ?1")
                .bind(&self.tenant)
                .fetch_all(&mut *self.tx)
                .await?;
        for (id, name) in members {
            directory
                .members
                .insert(parse(Uuid::parse_str(&id).ok())?, name);
        }
        let roles: Vec<(String, String)> =
            sqlx::query_as("SELECT role_id, name FROM replica_roles WHERE tenant_id = ?1")
                .bind(&self.tenant)
                .fetch_all(&mut *self.tx)
                .await?;
        for (id, name) in roles {
            directory
                .roles
                .insert(parse(Uuid::parse_str(&id).ok())?, name);
        }
        Ok(directory)
    }

    async fn replica_appearance(&mut self) -> Result<Option<ReplicaAppearance>, ObjectError> {
        let row: Option<(Option<String>, String, i64)> = sqlx::query_as(
            "SELECT theme, mode, pending FROM replica_appearance WHERE tenant_id = ?1",
        )
        .bind(&self.tenant)
        .fetch_optional(&mut *self.tx)
        .await?;
        Ok(row.map(|(theme, mode, pending)| ReplicaAppearance {
            choice: MemberAppearanceChoice { theme, mode },
            pending: pending != 0,
        }))
    }

    async fn put_replica_appearance(
        &mut self,
        appearance: Option<&ReplicaAppearance>,
    ) -> Result<(), ObjectError> {
        sqlx::query("DELETE FROM replica_appearance WHERE tenant_id = ?1")
            .bind(&self.tenant)
            .execute(&mut *self.tx)
            .await?;
        if let Some(appearance) = appearance {
            sqlx::query(
                "INSERT INTO replica_appearance (tenant_id, theme, mode, pending) \
                 VALUES (?1, ?2, ?3, ?4)",
            )
            .bind(&self.tenant)
            .bind(appearance.choice.theme.as_deref())
            .bind(&appearance.choice.mode)
            .bind(i64::from(appearance.pending))
            .execute(&mut *self.tx)
            .await?;
        }
        Ok(())
    }

    async fn hold_replica_conflict(
        &mut self,
        held: &crate::HeldConflictRow,
    ) -> Result<(), ObjectError> {
        let json = |value: &Option<Value>| {
            value
                .as_ref()
                .map(serde_json::to_string)
                .transpose()
                .map_err(|_| ObjectError::Invariant)
        };
        // Held again, the conflict keeps its place: `held_at` stays the
        // first.
        sqlx::query(
            "INSERT INTO replica_conflicts \
             (tenant_id, record_id, object, public_id, remote, held_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6) \
             ON CONFLICT (tenant_id, record_id) DO UPDATE SET object = excluded.object, \
             public_id = excluded.public_id, remote = excluded.remote",
        )
        .bind(&self.tenant)
        .bind(held.record_id.to_string())
        .bind(&held.object)
        .bind(&held.public_id)
        .bind(json(&held.remote)?)
        .bind(timestamp(held.held_at))
        .execute(&mut *self.tx)
        .await?;
        Ok(())
    }

    async fn held_replica_conflicts(&mut self) -> Result<Vec<crate::HeldConflictRow>, ObjectError> {
        type Row = (String, String, String, Option<String>, String);
        let rows: Vec<Row> = sqlx::query_as(
            "SELECT record_id, object, public_id, remote, held_at FROM replica_conflicts \
             WHERE tenant_id = ?1 ORDER BY held_at, record_id",
        )
        .bind(&self.tenant)
        .fetch_all(&mut *self.tx)
        .await?;
        rows.into_iter()
            .map(|(record_id, object, public_id, remote, held_at)| {
                let json = |value: Option<String>| {
                    value
                        .map(|value| serde_json::from_str(&value))
                        .transpose()
                        .map_err(|_| ObjectError::Invariant)
                };
                Ok(crate::HeldConflictRow {
                    record_id: Uuid::parse_str(&record_id).map_err(|_| ObjectError::Invariant)?,
                    object,
                    public_id,
                    remote: json(remote)?,
                    held_at: parse(parse_timestamp(&held_at))?,
                })
            })
            .collect()
    }

    async fn release_replica_conflict(&mut self, record_id: Uuid) -> Result<bool, ObjectError> {
        Ok(
            sqlx::query("DELETE FROM replica_conflicts WHERE tenant_id = ?1 AND record_id = ?2")
                .bind(&self.tenant)
                .bind(record_id.to_string())
                .execute(&mut *self.tx)
                .await?
                .rows_affected()
                > 0,
        )
    }

    async fn device_contacts_exports(
        &mut self,
        limit: u16,
    ) -> Result<Vec<crate::device_exports::DeviceContactsExport>, ObjectError> {
        let rows: Vec<(String, String, String, String)> = sqlx::query_as(
            "SELECT id, object, record, exported_at FROM replica_device_contacts_exports \
             WHERE tenant_id = ?1 ORDER BY exported_at, id LIMIT ?2",
        )
        .bind(&self.tenant)
        .bind(i64::from(limit))
        .fetch_all(&mut *self.tx)
        .await?;
        rows.into_iter()
            .map(|(id, object, record, exported_at)| {
                Ok(crate::device_exports::DeviceContactsExport {
                    id: Uuid::parse_str(&id).map_err(|_| ObjectError::Invariant)?,
                    object,
                    record,
                    exported_at: parse(parse_timestamp(&exported_at))?,
                })
            })
            .collect()
    }

    async fn queue_device_contacts_export(
        &mut self,
        export: &crate::device_exports::DeviceContactsExport,
    ) -> Result<(), ObjectError> {
        sqlx::query(
            "INSERT INTO replica_device_contacts_exports (tenant_id, id, object, record, exported_at) \
             VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT DO NOTHING",
        )
        .bind(&self.tenant)
        .bind(export.id.to_string())
        .bind(&export.object)
        .bind(&export.record)
        .bind(timestamp(export.exported_at))
        .execute(&mut *self.tx)
        .await?;
        Ok(())
    }

    async fn forget_device_contacts_export(&mut self, id: Uuid) -> Result<(), ObjectError> {
        sqlx::query("DELETE FROM replica_device_contacts_exports WHERE tenant_id = ?1 AND id = ?2")
            .bind(&self.tenant)
            .bind(id.to_string())
            .execute(&mut *self.tx)
            .await?;
        Ok(())
    }

    async fn device_contacts_exports_queued(&mut self) -> Result<u64, ObjectError> {
        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM replica_device_contacts_exports WHERE tenant_id = ?1",
        )
        .bind(&self.tenant)
        .fetch_one(&mut *self.tx)
        .await?;
        u64::try_from(count).map_err(|_| ObjectError::Invariant)
    }

    async fn note_device_contacts_export(
        &mut self,
        user_id: Uuid,
        id: Uuid,
        received_at: DateTime<Utc>,
    ) -> Result<bool, ObjectError> {
        let noted = sqlx::query(
            "INSERT INTO device_contacts_exports (tenant_id, user_id, id, received_at) \
             VALUES (?1, ?2, ?3, ?4) ON CONFLICT DO NOTHING",
        )
        .bind(&self.tenant)
        .bind(user_id.to_string())
        .bind(id.to_string())
        .bind(timestamp(received_at))
        .execute(&mut *self.tx)
        .await?;
        Ok(noted.rows_affected() == 1)
    }

    async fn device_contacts_exports_since(
        &mut self,
        user_id: Uuid,
        since: DateTime<Utc>,
    ) -> Result<u64, ObjectError> {
        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM device_contacts_exports \
             WHERE tenant_id = ?1 AND user_id = ?2 AND received_at >= ?3",
        )
        .bind(&self.tenant)
        .bind(user_id.to_string())
        .bind(timestamp(since))
        .fetch_one(&mut *self.tx)
        .await?;
        u64::try_from(count).map_err(|_| ObjectError::Invariant)
    }

    async fn replace_replica_directory(
        &mut self,
        directory: &ReplicaDirectory,
    ) -> Result<(), ObjectError> {
        for table in ["replica_members", "replica_roles"] {
            sqlx::query(&format!("DELETE FROM {table} WHERE tenant_id = ?1"))
                .bind(&self.tenant)
                .execute(&mut *self.tx)
                .await?;
        }
        for (id, name) in &directory.members {
            sqlx::query(
                "INSERT INTO replica_members (tenant_id, user_id, name) VALUES (?1, ?2, ?3)",
            )
            .bind(&self.tenant)
            .bind(id.to_string())
            .bind(name)
            .execute(&mut *self.tx)
            .await?;
        }
        for (id, name) in &directory.roles {
            sqlx::query("INSERT INTO replica_roles (tenant_id, role_id, name) VALUES (?1, ?2, ?3)")
                .bind(&self.tenant)
                .bind(id.to_string())
                .bind(name)
                .execute(&mut *self.tx)
                .await?;
        }
        Ok(())
    }

    async fn replica_manifest(&mut self) -> Result<Vec<(String, String)>, ObjectError> {
        let rows: Vec<(String, String)> = sqlx::query_as(
            "SELECT o.api_name, r.public_id FROM records r \
             JOIN replica_versions v ON v.tenant_id = r.tenant_id AND v.record_id = r.id \
             JOIN object_definitions o ON o.tenant_id = r.tenant_id AND o.id = r.object_id \
             WHERE r.tenant_id = ?1 \
             ORDER BY r.created_at, r.id",
        )
        .bind(&self.tenant)
        .fetch_all(&mut *self.tx)
        .await?;
        Ok(rows)
    }

    async fn forget_record(&mut self, record_id: Uuid) -> Result<(), ObjectError> {
        let id = record_id.to_string();
        for statement in [
            "DELETE FROM record_index WHERE tenant_id = ?1 AND record_id = ?2",
            "DELETE FROM record_unique WHERE tenant_id = ?1 AND record_id = ?2",
            "DELETE FROM record_references WHERE tenant_id = ?1 AND record_id = ?2",
            "DELETE FROM record_search_terms WHERE tenant_id = ?1 AND record_id = ?2",
            "DELETE FROM record_shares WHERE tenant_id = ?1 AND record_id = ?2",
            "DELETE FROM record_history WHERE tenant_id = ?1 AND record_id = ?2",
            "DELETE FROM record_activity WHERE tenant_id = ?1 AND record_id = ?2",
            "DELETE FROM refused_files WHERE tenant_id = ?1 AND record_id = ?2",
            "DELETE FROM replica_versions WHERE tenant_id = ?1 AND record_id = ?2",
            "DELETE FROM replica_pending_references WHERE tenant_id = ?1 AND record_id = ?2",
            "DELETE FROM replica_bases WHERE tenant_id = ?1 AND record_id = ?2",
            // A conflict on a record that leaves keeps no server values:
            // the member sees only that it is no longer available.
            "UPDATE replica_conflicts SET remote = NULL WHERE tenant_id = ?1 AND record_id = ?2",
            "DELETE FROM replica_assistant_marks WHERE tenant_id = ?1 AND record_id = ?2",
            "DELETE FROM replica_change_values WHERE tenant_id = ?1 AND record_id = ?2",
            "DELETE FROM record_cleared_lookups WHERE tenant_id = ?1 \
             AND (deleted_record_id = ?2 OR record_id = ?2)",
            "DELETE FROM records WHERE tenant_id = ?1 AND id = ?2",
        ] {
            sqlx::query(statement)
                .bind(&self.tenant)
                .bind(&id)
                .execute(&mut *self.tx)
                .await?;
        }
        Ok(())
    }

    async fn add_pending_reference(
        &mut self,
        record_id: Uuid,
        target_public_id: &str,
    ) -> Result<(), ObjectError> {
        sqlx::query(
            "INSERT INTO replica_pending_references (tenant_id, record_id, target_public_id) \
             VALUES (?1, ?2, ?3) ON CONFLICT DO NOTHING",
        )
        .bind(&self.tenant)
        .bind(record_id.to_string())
        .bind(target_public_id)
        .execute(&mut *self.tx)
        .await?;
        Ok(())
    }

    async fn take_pending_references(
        &mut self,
        target_public_id: &str,
    ) -> Result<Vec<Uuid>, ObjectError> {
        let rows: Vec<String> = sqlx::query_scalar(
            "DELETE FROM replica_pending_references WHERE tenant_id = ?1 AND target_public_id = ?2 \
             RETURNING record_id",
        )
        .bind(&self.tenant)
        .bind(target_public_id)
        .fetch_all(&mut *self.tx)
        .await?;
        rows.iter()
            .map(|id| Uuid::parse_str(id).map_err(|_| ObjectError::Invariant))
            .collect()
    }

    async fn put_assistant_mark(
        &mut self,
        position: i64,
        record_id: Uuid,
        marker: &crate::AssistantMarker,
    ) -> Result<(), ObjectError> {
        let (action_object, action_name) = match &marker.quick_action {
            Some(action) => (Some(action.object.as_str()), Some(action.name.as_str())),
            None => (None, None),
        };
        sqlx::query(
            "INSERT INTO replica_assistant_marks (tenant_id, position, record_id, assistant, \
             action_object, action_name) VALUES (?1, ?2, ?3, ?4, ?5, ?6) \
             ON CONFLICT (tenant_id, position) DO UPDATE SET record_id = excluded.record_id, \
             assistant = excluded.assistant, action_object = excluded.action_object, \
             action_name = excluded.action_name",
        )
        .bind(&self.tenant)
        .bind(position)
        .bind(record_id.to_string())
        .bind(marker.assistant.as_str())
        .bind(action_object)
        .bind(action_name)
        .execute(&mut *self.tx)
        .await?;
        Ok(())
    }

    async fn assistant_mark(
        &mut self,
        record_id: Uuid,
        after: i64,
        through: Option<i64>,
    ) -> Result<Option<crate::AssistantMarker>, ObjectError> {
        let row: Option<(String, Option<String>, Option<String>)> = sqlx::query_as(
            "SELECT assistant, action_object, action_name FROM replica_assistant_marks \
             WHERE tenant_id = ?1 AND record_id = ?2 AND position > ?3 \
             AND (?4 IS NULL OR position <= ?4) \
             ORDER BY position DESC LIMIT 1",
        )
        .bind(&self.tenant)
        .bind(record_id.to_string())
        .bind(after)
        .bind(through)
        .fetch_optional(&mut *self.tx)
        .await?;
        let Some((assistant, action_object, action_name)) = row else {
            return Ok(None);
        };
        let assistant = match assistant.as_str() {
            "siri" => crate::Assistant::Siri,
            "gemini" => crate::Assistant::Gemini,
            _ => return Err(ObjectError::Invariant),
        };
        let quick_action = match (action_object, action_name) {
            (Some(object), Some(name)) => Some(crate::MarkedQuickAction { object, name }),
            (None, None) => None,
            _ => return Err(ObjectError::Invariant),
        };
        Ok(Some(crate::AssistantMarker {
            assistant,
            quick_action,
        }))
    }

    async fn prune_assistant_marks(&mut self, through: i64) -> Result<(), ObjectError> {
        sqlx::query("DELETE FROM replica_assistant_marks WHERE tenant_id = ?1 AND position <= ?2")
            .bind(&self.tenant)
            .bind(through)
            .execute(&mut *self.tx)
            .await?;
        Ok(())
    }

    async fn put_change_values(
        &mut self,
        position: i64,
        record_id: Uuid,
        change: &crate::push::ChangeValues,
    ) -> Result<(), ObjectError> {
        let text = serde_json::to_string(change).map_err(|_| ObjectError::Invariant)?;
        sqlx::query(
            "INSERT INTO replica_change_values (tenant_id, position, record_id, change) \
             VALUES (?1, ?2, ?3, ?4) ON CONFLICT (tenant_id, position) \
             DO UPDATE SET record_id = excluded.record_id, change = excluded.change",
        )
        .bind(&self.tenant)
        .bind(position)
        .bind(record_id.to_string())
        .bind(text)
        .execute(&mut *self.tx)
        .await?;
        Ok(())
    }

    async fn change_values(
        &mut self,
        record_id: Uuid,
        after: i64,
    ) -> Result<BTreeMap<i64, crate::push::ChangeValues>, ObjectError> {
        let rows: Vec<(i64, String)> = sqlx::query_as(
            "SELECT position, change FROM replica_change_values \
             WHERE tenant_id = ?1 AND record_id = ?2 AND position > ?3 ORDER BY position",
        )
        .bind(&self.tenant)
        .bind(record_id.to_string())
        .bind(after)
        .fetch_all(&mut *self.tx)
        .await?;
        rows.into_iter()
            .map(|(position, text)| {
                serde_json::from_str(&text)
                    .map(|change| (position, change))
                    .map_err(|_| ObjectError::Invariant)
            })
            .collect()
    }

    async fn prune_change_values(&mut self, through: i64) -> Result<(), ObjectError> {
        sqlx::query("DELETE FROM replica_change_values WHERE tenant_id = ?1 AND position <= ?2")
            .bind(&self.tenant)
            .bind(through)
            .execute(&mut *self.tx)
            .await?;
        Ok(())
    }

    async fn drop_change_values(&mut self, record_id: Uuid) -> Result<(), ObjectError> {
        sqlx::query("DELETE FROM replica_change_values WHERE tenant_id = ?1 AND record_id = ?2")
            .bind(&self.tenant)
            .bind(record_id.to_string())
            .execute(&mut *self.tx)
            .await?;
        Ok(())
    }

    fn keeps_files(&self) -> bool {
        true
    }

    async fn add_record_file(&mut self, file: &RecordFile) -> Result<(), ObjectError> {
        let size = |bytes: u64| i64::try_from(bytes).map_err(|_| ObjectError::Invariant);
        sqlx::query(
            "INSERT INTO record_files (tenant_id, id, record_id, field_id, sealing_key, sha256, \
               bytes, preview_bytes, added_at, removed_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        )
        .bind(&self.tenant)
        .bind(file.id.to_string())
        .bind(file.record_id.to_string())
        .bind(file.field_id.to_string())
        .bind(file.key.as_ref().map(|key| &key.as_bytes()[..]))
        .bind(&file.sha256)
        .bind(size(file.bytes)?)
        .bind(file.preview_bytes.map(size).transpose()?)
        .bind(timestamp(file.added_at))
        .bind(file.removed_at.map(timestamp))
        .execute(&mut *self.tx)
        .await?;
        Ok(())
    }

    async fn record_file(&mut self, id: Uuid) -> Result<Option<RecordFile>, ObjectError> {
        let row = sqlx::query(
            "SELECT record_id, field_id, sealing_key, sha256, bytes, preview_bytes, added_at, \
               removed_at \
             FROM record_files WHERE tenant_id = ?1 AND id = ?2",
        )
        .bind(&self.tenant)
        .bind(id.to_string())
        .fetch_optional(&mut *self.tx)
        .await?;
        let Some(row) = row else {
            return Ok(None);
        };
        let uuid = |column: &str| {
            Uuid::parse_str(&row.try_get::<String, _>(column)?).map_err(|_| ObjectError::Invariant)
        };
        let size = |bytes: i64| u64::try_from(bytes).map_err(|_| ObjectError::Invariant);
        Ok(Some(RecordFile {
            id,
            record_id: uuid("record_id")?,
            field_id: uuid("field_id")?,
            key: row
                .try_get::<Option<&[u8]>, _>("sealing_key")?
                .map(|key| {
                    key.try_into()
                        .map(FileKey::from_bytes)
                        .map_err(|_| ObjectError::Invariant)
                })
                .transpose()?,
            sha256: row.try_get("sha256")?,
            bytes: size(row.try_get("bytes")?)?,
            preview_bytes: row
                .try_get::<Option<i64>, _>("preview_bytes")?
                .map(size)
                .transpose()?,
            added_at: time(&row, "added_at")?,
            removed_at: optional_time(&row, "removed_at")?,
        }))
    }

    async fn set_file_removed(
        &mut self,
        id: Uuid,
        at: Option<DateTime<Utc>>,
    ) -> Result<bool, ObjectError> {
        let changed = sqlx::query(
            "UPDATE record_files SET removed_at = ?3, reference = NULL \
             WHERE tenant_id = ?1 AND id = ?2 AND sealing_key IS NOT NULL",
        )
        .bind(&self.tenant)
        .bind(id.to_string())
        .bind(at.map(timestamp))
        .execute(&mut *self.tx)
        .await?
        .rows_affected();
        Ok(changed == 1)
    }

    async fn keep_file_reference(
        &mut self,
        id: Uuid,
        reference: &Value,
    ) -> Result<(), ObjectError> {
        sqlx::query(
            "UPDATE record_files SET reference = ?3 WHERE tenant_id = ?1 AND id = ?2 \
             AND sealing_key IS NOT NULL AND removed_at IS NOT NULL",
        )
        .bind(&self.tenant)
        .bind(id.to_string())
        .bind(encode(reference)?)
        .execute(&mut *self.tx)
        .await?;
        Ok(())
    }

    async fn removed_files(
        &mut self,
        record_id: Uuid,
        field_id: Uuid,
    ) -> Result<Vec<(Value, DateTime<Utc>)>, ObjectError> {
        let rows = sqlx::query(
            "SELECT reference, removed_at FROM record_files \
             WHERE tenant_id = ?1 AND record_id = ?2 AND field_id = ?3 \
               AND reference IS NOT NULL ORDER BY removed_at DESC, id DESC",
        )
        .bind(&self.tenant)
        .bind(record_id.to_string())
        .bind(field_id.to_string())
        .fetch_all(&mut *self.tx)
        .await?;
        rows.iter()
            .map(|row| {
                let reference = serde_json::from_str(&row.try_get::<String, _>("reference")?)
                    .map_err(|_| ObjectError::Invariant)?;
                Ok((reference, time(row, "removed_at")?))
            })
            .collect()
    }

    async fn keyed_files(&mut self, ids: &[Uuid]) -> Result<Vec<Uuid>, ObjectError> {
        let keyed: Vec<String> = sqlx::query_scalar(
            "SELECT id FROM record_files WHERE tenant_id = ?1 AND sealing_key IS NOT NULL \
             AND id IN (SELECT value FROM json_each(?2))",
        )
        .bind(&self.tenant)
        .bind(ids_json(ids)?)
        .fetch_all(&mut *self.tx)
        .await?;
        keyed
            .iter()
            .map(|id| Uuid::parse_str(id).map_err(|_| ObjectError::Invariant))
            .collect()
    }

    async fn erase_files(&mut self, ids: &[Uuid]) -> Result<u64, ObjectError> {
        let erased = sqlx::query_scalar(&format!(
            "{ERASE} AND id IN (SELECT value FROM json_each(?2)) RETURNING id"
        ))
        .bind(&self.tenant)
        .bind(ids_json(ids)?)
        .fetch_all(&mut *self.tx)
        .await?;
        self.erase_after_commit(erased)
    }

    async fn erase_removed_files(
        &mut self,
        before: DateTime<Utc>,
        limit: u32,
    ) -> Result<u64, ObjectError> {
        let erased = sqlx::query_scalar(&erase_removed_sql())
            .bind(&self.tenant)
            .bind(timestamp(before))
            .bind(i64::from(limit))
            .fetch_all(&mut *self.tx)
            .await?;
        self.erase_after_commit(erased)
    }

    async fn waiting_files(
        &mut self,
        before: Option<DateTime<Utc>>,
    ) -> Result<Vec<crate::RemovalFiles>, ObjectError> {
        let rows = sqlx::query(&waiting_files_sql())
            .bind(&self.tenant)
            .bind(before.map_or_else(|| NO_LIMIT.to_owned(), timestamp))
            .fetch_all(&mut *self.tx)
            .await?;
        rows.iter()
            .map(|row| {
                Ok(crate::RemovalFiles {
                    object: row.try_get("api_name")?,
                    plural_label: row.try_get("plural_label")?,
                    files: row.try_get("files")?,
                })
            })
            .collect()
    }

    async fn count_field_files(
        &mut self,
        object_id: Uuid,
        field_id: Option<Uuid>,
    ) -> Result<u64, ObjectError> {
        // What [`WAITING_FILES`] gains by the deletion.
        let count: i64 = sqlx::query_scalar(&format!(
            "{HELD} SELECT count(*) FROM field_definitions f \
             CROSS JOIN record_files h ON h.tenant_id = f.tenant_id AND h.field_id = f.id \
             WHERE f.tenant_id = ?1 AND f.object_id = ?2 AND (?3 IS NULL OR f.id = ?3) \
               AND f.deleted_at IS NULL AND f.suspended = 0 \
               AND h.sealing_key IS NOT NULL AND h.removed_at IS NULL \
               AND h.record_id NOT IN (SELECT id FROM held)"
        ))
        .bind(&self.tenant)
        .bind(object_id.to_string())
        .bind(field_id.map(|id| id.to_string()))
        .fetch_one(&mut *self.tx)
        .await?;
        u64::try_from(count).map_err(|_| ObjectError::Invariant)
    }

    fn files_erased(&self) -> u64 {
        self.erased.len() as u64
    }

    async fn erase_files_without_record(&mut self) -> Result<u64, ObjectError> {
        let erased = sqlx::query_scalar(&format!(
            "{ERASE} AND NOT EXISTS (SELECT 1 FROM records r \
               WHERE r.tenant_id = ?1 AND r.id = record_files.record_id) RETURNING id"
        ))
        .bind(&self.tenant)
        .fetch_all(&mut *self.tx)
        .await?;
        self.erase_after_commit(erased)
    }

    async fn add_refused_file(
        &mut self,
        refused: &RefusedImage,
        most: usize,
    ) -> Result<(), ObjectError> {
        sqlx::query(
            "INSERT INTO refused_files (tenant_id, id, record_id, field_id, at, code) \
             SELECT ?1, ?2, ?3, ?4, ?5, ?6 \
             WHERE EXISTS (SELECT 1 FROM records WHERE tenant_id = ?1 AND id = ?3) \
             ON CONFLICT (tenant_id, id) DO NOTHING",
        )
        .bind(&self.tenant)
        .bind(refused.id.to_string())
        .bind(refused.record_id.to_string())
        .bind(refused.field_id.to_string())
        .bind(timestamp(refused.at))
        .bind(&refused.code)
        .execute(&mut *self.tx)
        .await?;
        sqlx::query(
            "DELETE FROM refused_files WHERE tenant_id = ?1 AND id IN (SELECT id \
               FROM refused_files WHERE tenant_id = ?1 ORDER BY at DESC, id DESC \
               LIMIT -1 OFFSET ?2)",
        )
        .bind(&self.tenant)
        .bind(i64::try_from(most).map_err(|_| ObjectError::Invariant)?)
        .execute(&mut *self.tx)
        .await?;
        Ok(())
    }

    async fn refused_files(&mut self) -> Result<Vec<RefusedImage>, ObjectError> {
        let rows = sqlx::query(
            "SELECT id, record_id, field_id, at, code FROM refused_files \
             WHERE tenant_id = ?1 ORDER BY at, id",
        )
        .bind(&self.tenant)
        .fetch_all(&mut *self.tx)
        .await?;
        rows.iter()
            .map(|row| {
                Ok(RefusedImage {
                    id: uuid(row, "id")?,
                    record_id: uuid(row, "record_id")?,
                    field_id: uuid(row, "field_id")?,
                    at: time(row, "at")?,
                    code: row.try_get("code")?,
                })
            })
            .collect()
    }

    async fn forget_refused_file(&mut self, id: Uuid) -> Result<(), ObjectError> {
        sqlx::query("DELETE FROM refused_files WHERE tenant_id = ?1 AND id = ?2")
            .bind(&self.tenant)
            .bind(id.to_string())
            .execute(&mut *self.tx)
            .await?;
        Ok(())
    }

    async fn forget_erased_files(&mut self) -> Result<u64, ObjectError> {
        Ok(
            sqlx::query("DELETE FROM record_files WHERE tenant_id = ?1 AND sealing_key IS NULL")
                .bind(&self.tenant)
                .execute(&mut *self.tx)
                .await?
                .rows_affected(),
        )
    }

    async fn savepoint(&mut self) -> Result<(), ObjectError> {
        sqlx::query("SAVEPOINT object_step")
            .execute(&mut *self.tx)
            .await?;
        self.erased_at_savepoint = self.erased.len();
        Ok(())
    }

    async fn rollback_to_savepoint(&mut self) -> Result<(), ObjectError> {
        sqlx::query("ROLLBACK TO SAVEPOINT object_step")
            .execute(&mut *self.tx)
            .await?;
        // Files erased since have their keys back.
        self.erased.truncate(self.erased_at_savepoint);
        Ok(())
    }

    async fn release_savepoint(&mut self) -> Result<(), ObjectError> {
        sqlx::query("RELEASE SAVEPOINT object_step")
            .execute(&mut *self.tx)
            .await?;
        Ok(())
    }

    async fn commit(self: Box<Self>) -> Result<(), ObjectError> {
        self.tx.commit().await?;
        // Only now: a file goes after the commit that took its key.
        self.files.remove_erased(self.tenant_id, &self.erased);
        if !self.erased.is_empty() {
            // How many, and nothing that tells which.
            tracing::info!(files = self.erased.len(), "files erased");
        }
        Ok(())
    }
}

/// A member's widget as SQLite keeps it.
fn sqlite_personal_widget(
    row: &sqlx::sqlite::SqliteRow,
) -> Result<crate::PersonalWidget, ObjectError> {
    let id: String = row.try_get("id")?;
    let kind: String = row.try_get("kind")?;
    let fields: String = row.try_get("fields")?;
    let compare: Option<String> = row.try_get("compare")?;
    Ok(crate::PersonalWidget {
        id: Uuid::parse_str(&id).map_err(|_| ObjectError::Invariant)?,
        app_id: row.try_get("app_id")?,
        kind: crate::WidgetKind::parse(&kind).ok_or(ObjectError::Invariant)?,
        label: row.try_get("label")?,
        query: row.try_get("query")?,
        fields: serde_json::from_str(&fields).map_err(|_| ObjectError::Invariant)?,
        compare: compare
            .map(|compare| serde_json::from_str(&compare).map_err(|_| ObjectError::Invariant))
            .transpose()?,
        created_at: time(row, "created_at")?,
        updated_at: time(row, "updated_at")?,
    })
}

#[cfg(test)]
mod tests {
    use super::{FILE_SQLITE_MIGRATIONS, FROZEN_SQLITE_MIGRATIONS, SQLITE_MIGRATIONS};
    use platform_storage::sqlite::{SqliteTenantDatabases, TenantMigration};
    use sha2::{Digest, Sha256};
    use std::path::{Path, PathBuf};

    // `FIXTURE_SQLITE_MIGRATIONS`: the files in
    // `tests/fixtures/sqlite_migrations/`, listed by the same build script
    // code that lists `migrations/sqlite/`.
    include!(concat!(env!("OUT_DIR"), "/sqlite_migration_fixtures.rs"));

    fn number(id: &str) -> u32 {
        id.split_once('_')
            .and_then(|(number, _)| number.parse().ok())
            .unwrap_or_else(|| panic!("{id} starts with its number"))
    }

    /// Each tenant step's id starts with its number, and the numbers are
    /// unique and increase in the order the steps run, across the frozen
    /// steps and the files after them: two branches that took the same
    /// number fail here once both are merged.
    #[test]
    fn sqlite_migration_ids_are_unique_and_increasing() {
        assert_eq!(
            SQLITE_MIGRATIONS.len(),
            FROZEN_SQLITE_MIGRATIONS.len() + FILE_SQLITE_MIGRATIONS.len()
        );
        let combined = FROZEN_SQLITE_MIGRATIONS
            .iter()
            .chain(FILE_SQLITE_MIGRATIONS);
        let mut last = 0_u32;
        for (migration, expected) in SQLITE_MIGRATIONS.iter().zip(combined) {
            assert_eq!(
                migration, expected,
                "the frozen steps run first, then the files"
            );
            assert_eq!(migration.owner, crate::ENGINE_CONTEXT);
            let number = number(migration.id);
            assert!(
                number > last,
                "{} comes after {last:04} and must be numbered above it",
                migration.id
            );
            last = number;
        }
    }

    /// One digest over every frozen step's id and SQL checksum.
    fn digest(migrations: &[TenantMigration]) -> String {
        let mut all = Sha256::new();
        for migration in migrations {
            all.update(migration.id.as_bytes());
            all.update([0]);
            all.update(format!("{:x}", Sha256::digest(migration.sql.as_bytes())).as_bytes());
            all.update([b'\n']);
        }
        format!("{:x}", all.finalize())
    }

    /// The steps written before migrations moved to files never change: a
    /// workspace file that applied one refuses to open when its SQL
    /// differs by a byte. A step added to the frozen list, or an edit to
    /// one, fails here; a new step is a file in `migrations/sqlite/`.
    ///
    /// The list runs from 0001 to 0074 and holds 73 steps: 0072 was never
    /// used. The last three steps (0071, 0073 and 0074) merged while the
    /// one-file layout was being built and workspace files already hold
    /// their checksums, so they stay here, and files start at 0075.
    #[test]
    fn the_frozen_sqlite_migrations_are_unchanged() {
        assert_eq!(FROZEN_SQLITE_MIGRATIONS.len(), 73);
        assert_eq!(
            FROZEN_SQLITE_MIGRATIONS
                .last()
                .map(|migration| migration.id),
            Some("0074_quick_actions_presets_only")
        );
        assert_eq!(
            digest(FROZEN_SQLITE_MIGRATIONS),
            "dba9fa9a1c1fe48925b4e055d852c2df6ead8ca70d38d1a75e927b4b46ba2c76",
            "the frozen list is closed: add `migrations/sqlite/NNNN_name.sql` instead \
             (crates/platform-objects/migrations/sqlite/README.md)"
        );
    }

    fn sql_files(relative: &str) -> Vec<(String, PathBuf)> {
        let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join(relative);
        let mut files: Vec<(String, PathBuf)> = std::fs::read_dir(&directory)
            .expect("the migrations directory")
            .map(|entry| entry.expect("entry"))
            .map(|entry| {
                (
                    entry.file_name().to_string_lossy().into_owned(),
                    entry.path(),
                )
            })
            .filter(|(name, _)| name.ends_with(".sql"))
            .collect();
        files.sort();
        files
    }

    /// What the runner cannot run exactly as written. It splits a step on
    /// every semicolon and runs each piece, so a semicolon in a comment or
    /// a literal cuts a statement in two, and a piece holding only a
    /// comment is not a statement.
    fn problems(sql: &str) -> Vec<String> {
        let mut problems = Vec::new();
        if sql.starts_with('\u{feff}') {
            problems.push("starts with a byte-order mark".to_owned());
        }
        if sql.contains('\r') {
            problems.push("has a carriage return; migrations use LF line endings".to_owned());
        }
        if sql.contains("/*") {
            problems.push("has a block comment; use `--` comments".to_owned());
        }
        let mut code = String::new();
        for (index, line) in sql.lines().enumerate() {
            let (before, comment) = line.split_once("--").unwrap_or((line, ""));
            if comment.contains(';') {
                problems.push(format!("line {}: a semicolon in a comment", index + 1));
            }
            code.push_str(before);
            code.push('\n');
        }
        // A trigger's body holds statements of its own, each ended by a
        // semicolon, so the runner would cut it apart. `BEGIN` is refused
        // as a word anywhere outside a comment, which also keeps
        // transaction control out: the runner owns the transaction.
        if code
            .split(|character: char| !character.is_ascii_alphanumeric() && character != '_')
            .any(|word| word.eq_ignore_ascii_case("begin"))
        {
            problems.push(
                "has the word BEGIN; triggers and other BEGIN ... END bodies cannot be split"
                    .to_owned(),
            );
        }
        let mut pieces: Vec<&str> = code.split(';').collect();
        let after_last = pieces.pop().unwrap_or_default();
        if !after_last.trim().is_empty() {
            problems.push("the last statement does not end with a semicolon".to_owned());
        }
        if pieces.is_empty() {
            problems.push("holds no statement".to_owned());
        }
        for (index, piece) in pieces.iter().enumerate() {
            if piece.trim().is_empty() {
                problems.push(format!("statement {} is empty", index + 1));
            }
            if piece.matches('\'').count() % 2 != 0
                || piece.matches('"').count() % 2 != 0
                || piece.matches('`').count() % 2 != 0
                || piece.matches('[').count() != piece.matches(']').count()
            {
                problems.push(format!(
                    "statement {}: a semicolon inside a literal or a quoted name",
                    index + 1
                ));
            }
        }
        // After the last semicolon there is nothing, not even a comment: a
        // comment explains the statement after it, so every piece the
        // runner sends is a statement.
        if sql
            .rsplit_once(';')
            .is_some_and(|(_, rest)| !rest.trim().is_empty())
        {
            problems.push("text after the last semicolon".to_owned());
        }
        problems
    }

    #[test]
    fn the_migration_file_check_refuses_what_the_runner_cannot_split() {
        assert!(
            problems("-- why\nCREATE TABLE a (b TEXT);\n-- next\nCREATE INDEX c ON a (b);\n")
                .is_empty()
        );
        assert!(problems("CREATE TABLE a (b TEXT DEFAULT 'it''s');\n").is_empty());
        assert!(problems("CREATE TABLE [a] (`b` TEXT, beginning TEXT);\n").is_empty());
        for refused in [
            "-- first; then second\nCREATE TABLE a (b TEXT);\n",
            "CREATE TABLE a (b TEXT); -- one; two\n",
            "CREATE TABLE a (b TEXT DEFAULT 'x;y');\n",
            "CREATE TABLE \"a;b\" (c TEXT);\n",
            "CREATE TABLE a (b TEXT);\n-- trailing\n",
            "CREATE TABLE a (b TEXT);;\n",
            "CREATE TABLE a (b TEXT)\n",
            "/* why */ CREATE TABLE a (b TEXT);\n",
            "CREATE TABLE [a;b] (c TEXT);\n",
            "CREATE TABLE `a;b` (c TEXT);\n",
            "\u{feff}CREATE TABLE a (b TEXT);\n",
            "CREATE TRIGGER t AFTER INSERT ON a BEGIN UPDATE a SET b = 1; END;\n",
            "CREATE TRIGGER t AFTER INSERT ON a begin\n  UPDATE a SET b = 1;\nEND;\n",
            "BEGIN;\nCREATE TABLE a (b TEXT);\n",
            "CREATE TABLE a (b TEXT);\r\n",
            "-- only a comment\n",
            "",
        ] {
            assert!(!problems(refused).is_empty(), "{refused:?} is refused");
        }
    }

    /// Every file in `migrations/sqlite/` (and the test fixture beside it)
    /// is named `NNNN_name.sql`, is numbered above the frozen steps, is
    /// the step the build listed under that name, and holds only what the
    /// runner splits exactly.
    #[test]
    fn sqlite_migration_files_are_named_and_written_for_the_runner() {
        let name = regex::Regex::new(r"^\d{4}_[a-z0-9_]+\.sql$").expect("pattern");
        let frozen = FROZEN_SQLITE_MIGRATIONS
            .last()
            .map_or(0, |last| number(last.id));
        for (relative, listed) in [
            ("migrations/sqlite", FILE_SQLITE_MIGRATIONS),
            (
                "tests/fixtures/sqlite_migrations",
                FIXTURE_SQLITE_MIGRATIONS,
            ),
        ] {
            let files = sql_files(relative);
            assert_eq!(
                files.len(),
                listed.len(),
                "the build lists every file in {relative}"
            );
            for ((file, path), migration) in files.iter().zip(listed) {
                assert!(
                    name.is_match(file),
                    "{relative}/{file} is named NNNN_name.sql"
                );
                assert_eq!(file.strip_suffix(".sql"), Some(migration.id));
                assert!(
                    number(migration.id) > frozen,
                    "{relative}/{file} is numbered above the frozen steps ({frozen:04})"
                );
                assert!(
                    number(migration.id) > super::FILE_SQLITE_MIGRATIONS_ABOVE,
                    "the build refuses a file at or below the last frozen step"
                );
                let sql = std::fs::read_to_string(path).expect("the migration file");
                assert_eq!(
                    sql, migration.sql,
                    "{relative}/{file} is what was compiled in"
                );
                assert!(
                    sql.starts_with("-- "),
                    "{relative}/{file} starts with a `--` comment saying what it is for"
                );
                let problems = problems(&sql);
                assert!(problems.is_empty(), "{relative}/{file}: {problems:?}");
            }
        }
        assert!(
            !FIXTURE_SQLITE_MIGRATIONS.is_empty(),
            "the fixture directory holds a migration"
        );
    }

    /// A step that lives in a file is applied by a real workspace file,
    /// after the frozen steps, with its header comment, and is recorded
    /// under the file's name with the checksum of the file's bytes.
    #[tokio::test]
    async fn a_migration_from_a_file_is_applied_and_recorded() {
        let directory = tempfile::tempdir().expect("temp dir");
        let tenant = uuid::Uuid::now_v7();
        let mut migrations = SQLITE_MIGRATIONS.to_vec();
        migrations.extend_from_slice(FIXTURE_SQLITE_MIGRATIONS);
        let fixture = FIXTURE_SQLITE_MIGRATIONS[0];
        assert!(
            fixture.sql.starts_with("--"),
            "the fixture starts with a comment"
        );

        // A file made before the step existed gets it on its next open.
        let before = SqliteTenantDatabases::new(directory.path(), SQLITE_MIGRATIONS);
        let pool = before.pool(tenant).await.expect("pool");
        let tables: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM sqlite_master WHERE name = 'migration_fixture'",
        )
        .fetch_one(&pool)
        .await
        .expect("tables");
        assert_eq!(tables, 0);
        before.close_all().await;

        for _ in 0..2 {
            // The second pass finds the step recorded and runs nothing.
            let databases = SqliteTenantDatabases::new(directory.path(), &migrations);
            let pool = databases.pool(tenant).await.expect("pool");
            let objects: Vec<String> = sqlx::query_scalar(
                "SELECT name FROM sqlite_master WHERE tbl_name = 'migration_fixture' \
                 AND name NOT LIKE 'sqlite_%' ORDER BY name",
            )
            .fetch_all(&pool)
            .await
            .expect("objects");
            assert_eq!(
                objects,
                ["migration_fixture", "migration_fixture_tenant_idx"]
            );
            let recorded: Vec<(String, String)> = sqlx::query_as(
                "SELECT id, checksum FROM migration_ledger WHERE owner = ?1 ORDER BY id",
            )
            .bind(crate::ENGINE_CONTEXT)
            .fetch_all(&pool)
            .await
            .expect("ledger");
            let expected: Vec<(String, String)> = migrations
                .iter()
                .map(|migration| {
                    (
                        migration.id.to_owned(),
                        format!("{:x}", Sha256::digest(migration.sql.as_bytes())),
                    )
                })
                .collect();
            assert_eq!(recorded, expected, "every step is recorded once, in order");
            assert_eq!(recorded.last().map(|(id, _)| id.as_str()), Some(fixture.id));
            databases.close_all().await;
        }
    }

    /// The listing both build scripts use, compiled here to test it.
    mod migration_files {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../platform-db/migration_files.rs"
        ));
    }

    fn rules(above: Option<u32>, may_be_missing: bool) -> migration_files::Rules<'static> {
        migration_files::Rules {
            label: "migrations",
            above,
            may_be_missing,
        }
    }

    fn directory_of(files: &[&str]) -> tempfile::TempDir {
        let directory = tempfile::tempdir().expect("temp dir");
        for file in files {
            std::fs::write(directory.path().join(file), "-- A step.\nSELECT 1;\n").expect("file");
        }
        directory
    }

    #[test]
    fn the_build_lists_migration_files_in_order_and_ignores_other_files() {
        let directory = directory_of(&[
            "0003_c.sql",
            "0001_a.sql",
            "0010_b2.sql",
            "README.md",
            ".gitkeep",
        ]);
        assert_eq!(
            migration_files::list(directory.path(), &rules(None, false)),
            Ok(vec![
                "0001_a.sql".to_owned(),
                "0003_c.sql".to_owned(),
                "0010_b2.sql".to_owned()
            ])
        );
        // An empty directory lists as empty.
        let empty = directory_of(&["README.md"]);
        assert_eq!(
            migration_files::list(empty.path(), &rules(Some(74), false)),
            Ok(vec![])
        );
        assert_eq!(migration_files::number("0075_a.sql"), Some(75));
    }

    #[test]
    fn the_build_refuses_a_file_it_would_skip_or_run_out_of_order() {
        let refused = |directory: &tempfile::TempDir, above: Option<u32>, part: &str| {
            let error = migration_files::list(directory.path(), &rules(above, false))
                .expect_err("the listing is refused");
            assert!(error.contains(part), "{error:?} says {part:?}");
        };
        // Two files with one number.
        refused(
            &directory_of(&["0075_a.sql", "0075_b.sql"]),
            None,
            "have the same number",
        );
        // Names that are not `NNNN_name.sql`.
        for name in [
            "75_a.sql",
            "0075.sql",
            "0075_.sql",
            "0075-a.sql",
            "0075_A.sql",
            "00075_a.sql",
            "a.sql",
            ".sql",
        ] {
            refused(&directory_of(&[name]), None, "is not named NNNN_name.sql");
        }
        // A directory named like a migration.
        let directory = directory_of(&[]);
        std::fs::create_dir(directory.path().join("0075_a.sql")).expect("directory");
        refused(&directory, None, "is not a plain file");
        // A number at or below the frozen steps, and one above them.
        refused(
            &directory_of(&["0074_a.sql"]),
            Some(74),
            "must be numbered above 0074",
        );
        refused(
            &directory_of(&["0001_a.sql", "0075_b.sql"]),
            Some(74),
            "0001_a.sql",
        );
        assert!(migration_files::list(
            directory_of(&["0075_a.sql"]).path(),
            &rules(Some(74), false)
        )
        .is_ok());
        // A directory that is not there, unless it may be missing.
        let parent = directory_of(&[]);
        let missing = parent.path().join("missing");
        assert!(migration_files::list(&missing, &rules(None, false))
            .is_err_and(|error| error.starts_with("cannot list migrations/")));
        assert_eq!(
            migration_files::list(&missing, &rules(None, true)),
            Ok(vec![])
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_build_refuses_a_link_and_a_name_that_is_not_utf8() {
        use std::os::unix::ffi::OsStrExt;
        // A link, even to a real migration beside it.
        let directory = directory_of(&["0075_a.sql"]);
        std::os::unix::fs::symlink(
            directory.path().join("0075_a.sql"),
            directory.path().join("0076_b.sql"),
        )
        .expect("link");
        assert!(migration_files::list(directory.path(), &rules(None, false))
            .is_err_and(|error| error.contains("0076_b.sql is not a plain file")));
        // A name that is not UTF-8.
        let directory = directory_of(&[]);
        let name = std::ffi::OsStr::from_bytes(b"0075_\xff.sql");
        if std::fs::write(directory.path().join(name), "SELECT 1;\n").is_ok() {
            assert!(migration_files::list(directory.path(), &rules(None, false))
                .is_err_and(|error| error.contains("is not a UTF-8 file name")));
        }
    }
}
