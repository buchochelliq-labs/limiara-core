//! Renders the reads of the workspace's one recycle bin (ADR 0056 §3).
//!
//! One statement reads a page across every object, with the sharing rules
//! in it. The rows are found *from what the caller can see*, never by
//! walking the bin and leaving hidden rows out, so the work, and the time,
//! say nothing about them:
//!
//! - of an object whose every record the caller reads, from its own bin;
//! - of an object private to owners, from the owners (`records_bin_owner_idx`)
//!   and the caller's shares;
//! - of a detail object, from the masters the caller sees, in the bin or not.

use super::plan::Param;
use super::sql::{Dialect, Rendered, Writer};
use chrono::{DateTime, Utc};
use std::collections::BTreeMap;
use uuid::Uuid;

/// Objects whose records are visible to the same owners.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BinGroup {
    /// Private objects, seen by a record's own owner and shares.
    pub objects: Vec<Uuid>,
    /// The master-detail fields that give details to their masters' rule,
    /// and the private objects those masters are of.
    pub fields: Vec<Uuid>,
    pub masters: Vec<Uuid>,
}

/// Which records of the bin the caller may read: the rule a live record is
/// read by, except that a detail also follows a master in the bin.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BinScope {
    /// Objects whose every record the caller reads.
    pub open: Vec<Uuid>,
    /// Whether `open` is every object in service, so that nothing in the
    /// bin is hidden from the caller.
    pub everything: bool,
    /// The rest, by the owners whose records the caller sees.
    pub groups: BTreeMap<Vec<Uuid>, BinGroup>,
    pub user_id: Uuid,
    pub role_ids: Vec<Uuid>,
}

impl BinScope {
    pub fn is_empty(&self) -> bool {
        self.open.is_empty() && self.groups.is_empty()
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum BinSort {
    /// Deleted last first.
    #[default]
    Latest,
    /// Next to be removed first, which is deleted first.
    Oldest,
    Name,
}

/// The place of one row in the order asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BinKey {
    Time(DateTime<Utc>),
    Name(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BinPlan {
    /// The records to list.
    pub scope: BinScope,
    /// Everything the caller sees, also when `scope` is of one type: what
    /// went with a record that has a row is listed under that one.
    pub seen: BinScope,
    /// Only records this member deleted.
    pub deleted_by: Option<Uuid>,
    /// Text the name's key contains.
    pub search: Option<String>,
    pub sort: BinSort,
    pub after: Option<(BinKey, Uuid)>,
    /// Rows answered.
    pub limit: u32,
    /// Visible rows read, at least `limit`: a search looks through more
    /// than it answers.
    pub window: u32,
}

impl BinPlan {
    fn order(&self) -> (&'static str, &'static str, &'static str) {
        match self.sort {
            BinSort::Latest => ("deleted_at", "DESC", "<"),
            BinSort::Oldest => ("deleted_at", "ASC", ">"),
            BinSort::Name => ("name_key", "ASC", ">"),
        }
    }
}

fn ids(writer: &mut Writer, ids: &[Uuid]) {
    writer.push("(");
    for (index, id) in ids.iter().enumerate() {
        if index > 0 {
            writer.push(", ");
        }
        writer.bind_id(*id);
    }
    writer.push(")");
}

/// `r` is in the bin and has a row of its own: it went by itself, or the
/// record it went with is back, or `seen` does not let the caller see that
/// record's row, which would speak for it (ADR 0056 §4). A scalar subquery,
/// looked up by key for each row, never a list of the whole bin.
fn listed(writer: &mut Writer, tenant: Uuid, seen: &BinScope) {
    writer.push(
        " AND r.deleted_at IS NOT NULL AND (r.deleted_with IS NULL \
         OR (SELECT 1 FROM records p WHERE p.tenant_id = ",
    );
    writer.bind_id(tenant);
    writer.push(" AND p.id = r.deleted_with AND p.deleted_at IS NOT NULL");
    // A detail goes with a master, and masters are no details, so their own
    // rule is all there is to ask. It is asked of those who see everything
    // too: the record may be of an object out of service.
    writer.push(" AND (1 = 0");
    if !seen.open.is_empty() {
        writer.push(" OR p.object_id IN ");
        ids(writer, &seen.open);
    }
    for (owners, group) in &seen.groups {
        if group.objects.is_empty() {
            continue;
        }
        writer.push(" OR (p.object_id IN ");
        ids(writer, &group.objects);
        writer.push(" AND (p.owner_id IN ");
        ids(writer, owners);
        writer.push(" OR (SELECT 1 FROM record_shares s WHERE ");
        shared_with(writer, tenant, seen);
        writer.push(" AND s.record_id = p.id LIMIT 1) IS NOT NULL))");
    }
    writer.push(")) IS NULL)");
}

/// The page's conditions on `r`.
fn filters(writer: &mut Writer, tenant: Uuid, seen: &BinScope, plan: Option<&BinPlan>) {
    listed(writer, tenant, seen);
    let Some(plan) = plan else { return };
    if let Some(member) = plan.deleted_by {
        writer.push(" AND r.deleted_by = ");
        writer.bind_id(member);
    }
    if let Some((key, id)) = &plan.after {
        let (column, _, comparison) = plan.order();
        writer.push(&format!(" AND (r.{column}, r.id) {comparison} ("));
        writer.bind(match key {
            BinKey::Time(time) => Param::Time(*time),
            BinKey::Name(name) => Param::Text(name.clone()),
        });
        writer.push(", ");
        writer.bind_id(*id);
        writer.push(")");
    }
}

/// The records shared with the caller, as `s`.
fn shared_with(writer: &mut Writer, tenant: Uuid, scope: &BinScope) {
    writer.push("s.tenant_id = ");
    writer.bind_id(tenant);
    writer.push(" AND ((s.grantee_kind = 'user' AND s.grantee_id = ");
    writer.bind_id(scope.user_id);
    writer.push(")");
    if !scope.role_ids.is_empty() {
        writer.push(" OR (s.grantee_kind = 'role' AND s.grantee_id IN ");
        ids(writer, &scope.role_ids);
        writer.push(")");
    }
    writer.push(")");
}

/// Joins in the order written: SQLite keeps the order of a `CROSS JOIN`,
/// and a workspace file has no statistics to choose by.
fn join(dialect: Dialect) -> &'static str {
    match dialect {
        Dialect::Sqlite => " CROSS JOIN ",
        Dialect::Postgres => " JOIN ",
    }
}

/// Names the index on SQLite, which has no statistics to choose it by.
fn by_index(dialect: Dialect, index: &str) -> String {
    match dialect {
        Dialect::Sqlite => format!(" INDEXED BY {index}"),
        Dialect::Postgres => String::new(),
    }
}

/// The arms finding rows from owners, shares and masters, each a `SELECT`
/// of `column` of `r`.
fn arms(
    writer: &mut Writer,
    dialect: Dialect,
    tenant: Uuid,
    scope: &BinScope,
    plan: Option<&BinPlan>,
    column: &str,
    mut first: bool,
) {
    let seen = plan.map_or(scope, |plan| &plan.seen);
    let mut union = |writer: &mut Writer| {
        if !std::mem::take(&mut first) {
            writer.push(" UNION ");
        }
    };
    let join = join(dialect);
    let owner_index = by_index(dialect, "records_bin_owner_idx");
    let (mut private, mut fields) = (Vec::new(), Vec::new());
    for (owners, group) in &scope.groups {
        private.extend_from_slice(&group.objects);
        fields.extend_from_slice(&group.fields);
        if !group.objects.is_empty() {
            union(writer);
            writer.push(&format!(
                "SELECT {column} FROM records r{owner_index} WHERE r.tenant_id = "
            ));
            writer.bind_id(tenant);
            writer.push(" AND r.owner_id IN ");
            ids(writer, owners);
            writer.push(" AND r.object_id IN ");
            ids(writer, &group.objects);
            filters(writer, tenant, seen, plan);
        }
        if !group.fields.is_empty() {
            union(writer);
            writer.push(&format!(
                "SELECT {column} FROM records m{join}record_references l ON l.tenant_id = "
            ));
            writer.bind_id(tenant);
            writer.push(" AND l.target_id = m.id AND l.field_id IN ");
            ids(writer, &group.fields);
            writer.push(&format!("{join}records r ON r.tenant_id = "));
            writer.bind_id(tenant);
            writer.push(" AND r.id = l.record_id WHERE m.tenant_id = ");
            writer.bind_id(tenant);
            writer.push(" AND m.object_id IN ");
            ids(writer, &group.masters);
            writer.push(" AND m.owner_id IN ");
            ids(writer, owners);
            filters(writer, tenant, seen, plan);
        }
    }
    if !private.is_empty() {
        union(writer);
        writer.push(&format!(
            "SELECT {column} FROM record_shares s{join}records r ON r.tenant_id = "
        ));
        writer.bind_id(tenant);
        writer.push(" AND r.id = s.record_id WHERE ");
        shared_with(writer, tenant, scope);
        writer.push(" AND r.object_id IN ");
        ids(writer, &private);
        filters(writer, tenant, seen, plan);
    }
    if !fields.is_empty() {
        union(writer);
        writer.push(&format!(
            "SELECT {column} FROM record_shares s{join}record_references l ON l.tenant_id = "
        ));
        writer.bind_id(tenant);
        writer.push(" AND l.target_id = s.record_id AND l.field_id IN ");
        ids(writer, &fields);
        writer.push(&format!("{join}records r ON r.tenant_id = "));
        writer.bind_id(tenant);
        writer.push(" AND r.id = l.record_id WHERE ");
        shared_with(writer, tenant, scope);
        filters(writer, tenant, seen, plan);
    }
}

/// The rows of the open objects, no more than one window of them.
fn open_arm(writer: &mut Writer, dialect: Dialect, tenant: Uuid, plan: &BinPlan) {
    let (column, direction, _) = plan.order();
    let order = format!(" ORDER BY r.{column} {direction}, r.id {direction} LIMIT ");
    let window = Param::Int(i64::from(plan.window) + 1);
    // Every row walked is one the caller sees, or one they deleted: the
    // whole bin is walked only for someone who reads all of it.
    let walks = plan.scope.everything || plan.deleted_by.is_some();
    if dialect == Dialect::Postgres && !walks {
        // One window from each object's own bin, by its index.
        writer.push("SELECT t.id FROM (VALUES ");
        for (index, object) in plan.scope.open.iter().enumerate() {
            writer.push(if index > 0 { ", (" } else { "(" });
            writer.bind_id(*object);
            writer.push(")");
        }
        writer.push(") o (id) CROSS JOIN LATERAL (SELECT r.id FROM records r WHERE r.tenant_id = ");
        writer.bind_id(tenant);
        writer.push(" AND r.object_id = o.id");
        filters(writer, tenant, &plan.seen, Some(plan));
        writer.push(&order);
        writer.bind(window);
        writer.push(") t");
        return;
    }
    let index = match (plan.deleted_by, plan.sort) {
        (Some(_), _) => "records_bin_deleter_idx",
        (None, BinSort::Name) if walks => "records_bin_name_idx",
        (None, _) if walks => "records_tenant_bin_idx",
        (None, BinSort::Name) => "records_bin_object_name_idx",
        (None, _) => "records_bin_object_idx",
    };
    writer.push(&format!(
        "SELECT t.id FROM (SELECT r.id FROM records r{} WHERE r.tenant_id = ",
        by_index(dialect, index)
    ));
    writer.bind_id(tenant);
    writer.push(" AND r.object_id IN ");
    ids(writer, &plan.scope.open);
    filters(writer, tenant, &plan.seen, Some(plan));
    writer.push(&order);
    writer.bind(window);
    writer.push(") t");
}

/// A page of the bin. Each row carries `matches`, whether the search finds
/// it, and `more`, whether visible rows follow the window: the window's last
/// row is answered then too, so that a cursor can name it.
pub fn page(dialect: Dialect, tenant: Uuid, plan: &BinPlan) -> Rendered {
    let mut writer = Writer::new(dialect, tenant);
    let (column, direction, _) = plan.order();
    writer.push("WITH visible AS (");
    let open = !plan.scope.open.is_empty();
    if open {
        open_arm(&mut writer, dialect, tenant, plan);
    }
    arms(
        &mut writer,
        dialect,
        tenant,
        &plan.scope,
        Some(plan),
        "r.id",
        !open,
    );
    writer.push(&format!(
        "), scanned AS (SELECT r.id, r.object_id, r.public_id, r.name, r.name_key, r.version, \
         r.owner_id, r.deleted_at, r.deleted_by, \
         row_number() OVER (ORDER BY r.{column} {direction}, r.id {direction}) AS place \
         FROM visible v{}records r ON r.tenant_id = ",
        join(dialect)
    ));
    writer.bind_id(tenant);
    writer.push(&format!(
        " AND r.id = v.id ORDER BY r.{column} {direction}, r.id {direction} LIMIT "
    ));
    writer.bind(Param::Int(i64::from(plan.window) + 1));
    writer.push("), judged AS (SELECT w.*, ");
    match &plan.search {
        None => {
            writer.push("1 = 1");
        }
        Some(term) => {
            writer.push(match dialect {
                Dialect::Postgres => "strpos(w.name_key, ",
                Dialect::Sqlite => "instr(w.name_key, ",
            });
            writer.bind(Param::Text(term.clone()));
            writer.push(") > 0");
        }
    }
    writer.push(" AS matches, (SELECT count(*) FROM scanned) > ");
    writer.bind(Param::Int(i64::from(plan.window)));
    writer.push(
        " AS more FROM scanned w) \
         SELECT id, object_id, public_id, name, name_key, version, owner_id, deleted_at, \
           deleted_by, matches, more, place FROM judged WHERE place <= ",
    );
    writer.bind(Param::Int(i64::from(plan.window)));
    writer.push(" AND (matches OR (more AND place = ");
    writer.bind(Param::Int(i64::from(plan.window)));
    writer.push(")) ORDER BY place LIMIT ");
    writer.bind(Param::Int(i64::from(plan.limit) + 2));
    writer.finish()
}

/// The objects with a row the caller sees.
pub fn types(dialect: Dialect, tenant: Uuid, scope: &BinScope) -> Rendered {
    let mut writer = Writer::new(dialect, tenant);
    let open = !scope.open.is_empty();
    if open {
        // One look into each object's bin.
        writer.push("SELECT o.id AS object_id FROM object_definitions o WHERE o.tenant_id = ");
        writer.bind_id(tenant);
        writer.push(" AND o.id IN ");
        ids(&mut writer, &scope.open);
        writer.push(&format!(
            " AND (SELECT 1 FROM records r{} WHERE r.tenant_id = ",
            by_index(dialect, "records_bin_object_idx")
        ));
        writer.bind_id(tenant);
        writer.push(" AND r.object_id = o.id");
        filters(&mut writer, tenant, scope, None);
        writer.push(" LIMIT 1) IS NOT NULL");
    }
    arms(
        &mut writer,
        dialect,
        tenant,
        scope,
        None,
        "r.object_id AS object_id",
        !open,
    );
    writer.finish()
}

/// `alias` is a record the caller may read by the bin's rule, probed row by
/// row: for the few records a page's rows lead to.
fn readable(writer: &mut Writer, tenant: Uuid, scope: &BinScope, alias: &str) {
    writer.push("(1 = 0");
    if !scope.open.is_empty() {
        writer.push(&format!(" OR {alias}.object_id IN "));
        ids(writer, &scope.open);
    }
    for (owners, group) in &scope.groups {
        if !group.objects.is_empty() {
            writer.push(&format!(" OR ({alias}.object_id IN "));
            ids(writer, &group.objects);
            writer.push(&format!(" AND ({alias}.owner_id IN "));
            ids(writer, owners);
            writer.push(" OR EXISTS (SELECT 1 FROM record_shares s WHERE ");
            shared_with(writer, tenant, scope);
            writer.push(&format!(" AND s.record_id = {alias}.id)))"));
        }
        if !group.fields.is_empty() {
            writer.push(" OR EXISTS (SELECT 1 FROM record_references l JOIN records m ON m.tenant_id = l.tenant_id AND m.id = l.target_id WHERE l.tenant_id = ");
            writer.bind_id(tenant);
            writer.push(&format!(" AND l.record_id = {alias}.id AND l.field_id IN "));
            ids(writer, &group.fields);
            writer.push(" AND (m.owner_id IN ");
            ids(writer, owners);
            writer.push(" OR EXISTS (SELECT 1 FROM record_shares s WHERE ");
            shared_with(writer, tenant, scope);
            writer.push(" AND s.record_id = m.id)))");
        }
    }
    writer.push(")");
}

/// How many of the records deleted with each of `roots` the caller may
/// read; a root with none is left out.
pub fn linked(dialect: Dialect, tenant: Uuid, scope: &BinScope, roots: &[Uuid]) -> Rendered {
    let mut writer = Writer::new(dialect, tenant);
    writer.push(
        "SELECT d.deleted_with AS root, count(*) AS records FROM records d WHERE d.tenant_id = ",
    );
    writer.bind_id(tenant);
    writer.push(" AND d.deleted_with IN ");
    ids(&mut writer, roots);
    writer.push(" AND d.deleted_at IS NOT NULL AND ");
    readable(&mut writer, tenant, scope, "d");
    writer.push(" GROUP BY d.deleted_with");
    writer.finish()
}

/// The masters of `details` through `fields`, with the strongest share the
/// caller holds on each: 2 to edit, 1 to read.
pub fn masters(
    dialect: Dialect,
    tenant: Uuid,
    scope: &BinScope,
    details: &[Uuid],
    fields: &[Uuid],
) -> Rendered {
    let mut writer = Writer::new(dialect, tenant);
    writer.push(
        "SELECT l.record_id, l.field_id, m.object_id, m.public_id, m.name, m.version, m.owner_id, \
         m.deleted_at, CAST((SELECT max(CASE s.access WHEN 'edit' THEN 2 ELSE 1 END) \
         FROM record_shares s WHERE ",
    );
    shared_with(&mut writer, tenant, scope);
    writer.push(&format!(
        " AND s.record_id = m.id) AS BIGINT) AS share \
         FROM record_references l{}records m ON m.tenant_id = l.tenant_id AND m.id = l.target_id \
         WHERE l.tenant_id = ",
        join(dialect)
    ));
    writer.bind_id(tenant);
    writer.push(" AND l.record_id IN ");
    ids(&mut writer, details);
    writer.push(" AND l.field_id IN ");
    ids(&mut writer, fields);
    writer.finish()
}
