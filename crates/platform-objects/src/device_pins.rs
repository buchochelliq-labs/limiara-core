//! Device pins (ADR 0041 §8, "Always on the device"): a plugin object may
//! declare a query whose matching records a synced device always keeps in
//! full, with the records they point at and those that point at them.
//!
//! A pin decides only where a record is kept on a device, never whether it
//! is there. The server answers a pin as the member, through the query
//! language, so sharing and object permissions decide exactly as they do
//! for any query: a record the member may not read is never pinned, the
//! revocation set still removes a record they lose, the offline lease
//! still locks the replica and a wipe still deletes it.
//!
//! Tiered storage (ADR 0024, "Tiered storage") is not built yet, so a
//! replica keeps every record it holds in full. Today a pin therefore
//! means: now and then, after a sync, the device asks for the pinned
//! records and fetches any it does not hold, so they are on the phone
//! before the member goes offline even when the change log could not bring
//! them (a record shared with the member after the device's first sync, or
//! one their replica dropped). Once
//! records can move to cold storage, the pin is also what keeps them out
//! of it.

use crate::query::limits::{IN_VALUES, PAGE_SIZE_MAX};
use crate::query::parse::{self, Comparison, Expr, Literal, Operator};
use crate::related::literal;
use crate::service::ObjectService;
use crate::{FieldType, ObjectDefinition, ObjectError, ObjectTx, QueryRequest};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// The records a pin keeps when its manifest gives no cap.
pub const DEVICE_PIN_CAP_DEFAULT: u32 = 500;
/// The most records a pin may keep, and each of its related sets.
pub const DEVICE_PIN_CAP_MAX: u32 = 2_000;

/// A pin's cap is out of range: 1 to [`DEVICE_PIN_CAP_MAX`].
pub const DEVICE_PIN_CAP_INVALID: &str = "plugin.device_pin_cap_invalid";
/// A pin's filter does not bound the records it keeps: it needs a lower
/// and an upper bound on one indexed date or date-time field, joined to
/// the rest of the filter by `AND`.
pub const DEVICE_PIN_UNBOUNDED: &str = "plugin.device_pin_unbounded";
/// A pin's filter is not a condition the query language takes on the
/// object, or its related sets name fields that are not lookups.
pub const DEVICE_PIN_INVALID: &str = "plugin.device_pin_invalid";

/// An object's device pin, with API names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DevicePin {
    /// A `WHERE` condition on the object, in the query language.
    pub filter: String,
    pub cap: u32,
    /// Lookup fields whose records are kept with each pinned record.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lookups: Vec<String>,
    /// Records pointing at a pinned record through a lookup.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<DevicePinChild>,
}

/// Records of `object` whose lookup `field` points at a pinned record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DevicePinChild {
    pub object: String,
    pub field: String,
}

impl DevicePin {
    /// The pin a manifest declares, with its fields' API names.
    pub fn from_decl(plugin_id: &str, declared: &plugin_contract::DevicePinDecl) -> Self {
        Self {
            filter: declared.filter.trim().to_owned(),
            cap: declared.cap.unwrap_or(DEVICE_PIN_CAP_DEFAULT),
            lookups: declared
                .lookups
                .iter()
                .map(|field| format!("{plugin_id}:{field}"))
                .collect(),
            children: declared
                .children
                .iter()
                .map(|child| DevicePinChild {
                    object: format!("{plugin_id}:{}", child.object),
                    field: format!("{plugin_id}:{}", child.field),
                })
                .collect(),
        }
    }

    fn query(&self, object: &str, select: &[&str], order: &str) -> String {
        format!(
            "SELECT {} FROM {object} WHERE {} ORDER BY {order}",
            select.join(", "),
            self.filter
        )
    }
}

fn pin_issue(object: &str, code: &'static str, detail: impl Into<String>) -> ObjectError {
    ObjectError::invalid(format!("{object}/device_pin"), code, detail)
}

/// The field a pin's filter bounds from below and above, when it does.
/// Only conditions joined by `AND` at the top count, since an `OR` or a
/// `NOT` can widen what the bounds allow.
fn bounded_field(filter: &Expr, object: &ObjectDefinition) -> Option<String> {
    let conditions: Vec<&Expr> = match filter {
        Expr::And(parts) => parts.iter().collect(),
        other => vec![other],
    };
    let mut lower = BTreeSet::new();
    let mut upper = BTreeSet::new();
    for condition in conditions {
        let Expr::Condition(condition) = condition else {
            continue;
        };
        let [name] = condition.path.segments.as_slice() else {
            continue;
        };
        let Some(field) = object.field(name).filter(|field| {
            field.is_active()
                && field.is_indexed()
                && matches!(field.field_type, FieldType::Date | FieldType::DateTime)
        }) else {
            continue;
        };
        let Operator::Compare(comparison, value) = &condition.operator else {
            continue;
        };
        if !matches!(
            value,
            Literal::Date(_) | Literal::DateTime(_) | Literal::Relative(_)
        ) {
            continue;
        }
        let name = field.api_name.clone();
        match comparison {
            Comparison::Eq => {
                lower.insert(name.clone());
                upper.insert(name);
            }
            Comparison::Gt | Comparison::Ge => {
                lower.insert(name);
            }
            Comparison::Lt | Comparison::Le => {
                upper.insert(name);
            }
            Comparison::Ne => {}
        }
    }
    lower.intersection(&upper).next().cloned()
}

impl ObjectService {
    /// Checks the pin a plugin's object declares, once the object's fields
    /// are installed: its cap, its filter's shape, and that the filter
    /// bounds the records it keeps. A pin that fails is refused with its
    /// own stable code, and the installation with it.
    pub(crate) async fn check_device_pin(
        &self,
        tx: &mut dyn ObjectTx,
        object: &ObjectDefinition,
    ) -> Result<(), ObjectError> {
        let Some(pin) = &object.device_pin else {
            return Ok(());
        };
        let name = object.api_name.as_str();
        if !(1..=DEVICE_PIN_CAP_MAX).contains(&pin.cap) {
            return Err(pin_issue(
                name,
                DEVICE_PIN_CAP_INVALID,
                format!("a device pin keeps 1 to {DEVICE_PIN_CAP_MAX} records"),
            ));
        }
        let query = parse::parse(&pin.query(name, &["id"], "id")).map_err(|error| {
            pin_issue(
                name,
                DEVICE_PIN_INVALID,
                format!("the filter is not a condition: {}", error.message),
            )
        })?;
        let filter = query
            .filter
            .as_ref()
            .ok_or_else(|| pin_issue(name, DEVICE_PIN_INVALID, "the filter is not a condition"))?;
        // Every path names the object's own fields or its standard ones, so
        // the pin never reads through a lookup into another object.
        let standard = ["id", "name", "owner", "created_at", "updated_at"];
        for path in crate::query::every_path(&query) {
            let [segment] = path.segments.as_slice() else {
                return Err(pin_issue(
                    name,
                    DEVICE_PIN_INVALID,
                    "the filter names only the object's own fields",
                ));
            };
            if !standard.contains(&segment.as_str()) && object.field(segment).is_none() {
                return Err(pin_issue(
                    name,
                    DEVICE_PIN_INVALID,
                    format!("the filter names {segment}, which is not one of the object's fields"),
                ));
            }
        }
        if !crate::query::subqueries(&query).is_empty() {
            return Err(pin_issue(
                name,
                DEVICE_PIN_INVALID,
                "the filter takes no subqueries",
            ));
        }
        if bounded_field(filter, object).is_none() {
            return Err(pin_issue(
                name,
                DEVICE_PIN_UNBOUNDED,
                "the filter must bound one indexed date or date-time field from below and above, joined by AND",
            ));
        }
        for lookup in &pin.lookups {
            let is_lookup = object
                .field(lookup)
                .is_some_and(|field| field.field_type == FieldType::Lookup);
            if !is_lookup {
                return Err(pin_issue(
                    name,
                    DEVICE_PIN_INVALID,
                    format!("{lookup} is not one of the object's lookups"),
                ));
            }
        }
        for child in &pin.children {
            let points_here = tx
                .object_by_api_name(&child.object)
                .await?
                .and_then(|owner| owner.field(&child.field).cloned())
                .is_some_and(|field| {
                    field.field_type == FieldType::Lookup
                        && field.reference_object.as_deref() == Some(name)
                });
            if !points_here {
                return Err(pin_issue(
                    name,
                    DEVICE_PIN_INVALID,
                    format!("{}.{} is not a lookup to {name}", child.object, child.field),
                ));
            }
        }
        Ok(())
    }

    /// The records each of the caller's device pins keeps, by object API
    /// name and public ID: those matching each pin, up to its cap, then the
    /// records their lookups name and the children pointing at them, up to
    /// the cap each. Everything is read as the caller through the query
    /// language, so a pin never names a record the caller may not read,
    /// and an object they cannot read pins nothing.
    pub async fn pinned_records(&self) -> Result<BTreeMap<String, Vec<String>>, ObjectError> {
        let mut tx = self.begin().await?;
        let access = self.access(tx.as_mut()).await?;
        let mut kept: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let objects = tx.list_objects().await?;
        for listed in objects {
            let Some(object) = tx
                .object_by_api_name(&listed.api_name)
                .await?
                .filter(ObjectDefinition::is_active)
            else {
                continue;
            };
            let Some(pin) = object.device_pin.clone() else {
                continue;
            };
            if !access.for_object(object.id).read {
                continue;
            }
            let Some(order) = bounded_field_text(&pin, &object) else {
                continue;
            };
            let cap = usize::try_from(pin.cap).unwrap_or(usize::MAX);
            // Lookups the member may not read are left out of the select,
            // which would otherwise fail to plan.
            let hidden = self.hidden_fields(tx.as_mut(), &access, &object).await?;
            let lookups: Vec<&str> = pin
                .lookups
                .iter()
                .map(String::as_str)
                .filter(|lookup| !hidden.contains(*lookup) && object.field(lookup).is_some())
                .collect();
            let mut select = vec!["id"];
            select.extend(lookups.iter().copied());
            let text = pin.query(&object.api_name, &select, &format!("{order}, id"));
            let rows = match self.read_rows(tx.as_mut(), &access, &text, cap).await {
                Ok(rows) => rows,
                // A pin that no longer plans for this member, such as one
                // naming a field they cannot read, keeps nothing.
                Err(ObjectError::Validation(_) | ObjectError::PermissionDenied) => continue,
                Err(error) => return Err(error),
            };
            let mut ids = Vec::new();
            let mut targets: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
            for row in &rows {
                if let Some(Value::String(id)) = row.get("id") {
                    ids.push(id.clone());
                }
                for lookup in &lookups {
                    let (Some(Value::String(target)), Some(field)) =
                        (row.get(*lookup), object.field(lookup))
                    else {
                        continue;
                    };
                    if let Some(reference) = &field.reference_object {
                        targets
                            .entry(reference.clone())
                            .or_default()
                            .insert(target.clone());
                    }
                }
            }
            kept.entry(object.api_name.clone())
                .or_default()
                .extend(ids.iter().cloned());
            for (target, wanted) in targets {
                let found = self
                    .readable_ids(tx.as_mut(), &access, &target, &wanted, cap)
                    .await?;
                kept.entry(target).or_default().extend(found);
            }
            for child in &pin.children {
                let found = self
                    .children_of(tx.as_mut(), &access, child, &ids, cap)
                    .await?;
                kept.entry(child.object.clone()).or_default().extend(found);
            }
        }
        tx.commit().await?;
        Ok(kept
            .into_iter()
            .filter(|(_, ids)| !ids.is_empty())
            .map(|(object, ids)| (object, ids.into_iter().collect()))
            .collect())
    }

    /// Up to `cap` rows of `text`, page by page, as the caller.
    async fn read_rows(
        &self,
        tx: &mut dyn ObjectTx,
        access: &crate::ObjectAccess,
        text: &str,
        cap: usize,
    ) -> Result<Vec<serde_json::Map<String, Value>>, ObjectError> {
        let mut rows = Vec::new();
        let mut cursor = None;
        while rows.len() < cap {
            let left = u16::try_from(cap - rows.len())
                .unwrap_or(PAGE_SIZE_MAX)
                .min(PAGE_SIZE_MAX);
            let request = QueryRequest {
                q: text.to_owned(),
                cursor: cursor.take(),
                page_size: Some(left),
                include_deleted: false,
                include_archived: true,
            };
            let result = self.query_in(tx, access, &request).await?;
            rows.extend(result.rows);
            match result.next_cursor {
                Some(next) => cursor = Some(next),
                None => break,
            }
        }
        rows.truncate(cap);
        Ok(rows)
    }

    /// Of `wanted`, the records of `object` the caller may read, up to
    /// `cap`. An object they cannot read gives none.
    async fn readable_ids(
        &self,
        tx: &mut dyn ObjectTx,
        access: &crate::ObjectAccess,
        object: &str,
        wanted: &BTreeSet<String>,
        cap: usize,
    ) -> Result<Vec<String>, ObjectError> {
        let readable = tx
            .object_by_api_name(object)
            .await?
            .filter(ObjectDefinition::is_active)
            .is_some_and(|definition| access.for_object(definition.id).read);
        if !readable {
            return Ok(Vec::new());
        }
        let wanted: Vec<&String> = wanted.iter().take(cap).collect();
        let mut found = Vec::new();
        for chunk in wanted.chunks(IN_VALUES) {
            let values: Vec<String> = chunk.iter().map(|id| literal(id)).collect();
            let text = format!(
                "SELECT id FROM {object} WHERE id IN ({}) ORDER BY id",
                values.join(", ")
            );
            found.extend(ids_of(
                self.read_rows(tx, access, &text, chunk.len()).await?,
            ));
        }
        Ok(found)
    }

    /// The records of `child.object` pointing at `parents` through
    /// `child.field`, up to `cap`, as the caller. `parents` are in the
    /// pin's order, earliest first, and so are the children kept: when the
    /// cap cuts them off, the earliest parents keep all their children.
    async fn children_of(
        &self,
        tx: &mut dyn ObjectTx,
        access: &crate::ObjectAccess,
        child: &DevicePinChild,
        parents: &[String],
        cap: usize,
    ) -> Result<Vec<String>, ObjectError> {
        let readable = tx
            .object_by_api_name(&child.object)
            .await?
            .filter(ObjectDefinition::is_active)
            .is_some_and(|definition| access.for_object(definition.id).read);
        if !readable {
            return Ok(Vec::new());
        }
        let mut found = Vec::new();
        for chunk in parents.chunks(IN_VALUES) {
            if found.len() >= cap {
                break;
            }
            let left = cap - found.len();
            let values: Vec<String> = chunk.iter().map(|id| literal(id)).collect();
            let text = format!(
                "SELECT id, {field} FROM {} WHERE {field} IN ({}) ORDER BY id",
                child.object,
                values.join(", "),
                field = child.field,
            );
            // One more than is left tells whether the cap cuts the chunk.
            let rows = match self.read_rows(tx, access, &text, left + 1).await {
                Ok(rows) => rows,
                // A lookup the member cannot read pins no children.
                Err(ObjectError::Validation(_) | ObjectError::PermissionDenied) => break,
                Err(error) => return Err(error),
            };
            let mut by_parent: BTreeMap<String, Vec<String>> = BTreeMap::new();
            let cut = rows.len() > left;
            if !cut {
                for mut row in rows {
                    if let (Some(Value::String(id)), Some(Value::String(parent))) =
                        (row.remove("id"), row.remove(&child.field))
                    {
                        by_parent.entry(parent).or_default().push(id);
                    }
                }
            }
            for parent in chunk {
                if found.len() >= cap {
                    break;
                }
                let children = if cut {
                    // The cap falls inside this chunk: parent by parent, in
                    // the pin's order, so the earliest keep theirs.
                    let text = format!(
                        "SELECT id FROM {} WHERE {} = {} ORDER BY id",
                        child.object,
                        child.field,
                        literal(parent)
                    );
                    ids_of(self.read_rows(tx, access, &text, cap - found.len()).await?)
                } else {
                    by_parent.remove(parent).unwrap_or_default()
                };
                found.extend(children);
            }
        }
        found.truncate(cap);
        Ok(found)
    }
}

/// The bounded field of a stored pin, to order its records by, so the cap
/// keeps the earliest.
fn bounded_field_text(pin: &DevicePin, object: &ObjectDefinition) -> Option<String> {
    let query = parse::parse(&pin.query(&object.api_name, &["id"], "id")).ok()?;
    bounded_field(query.filter.as_ref()?, object)
}

fn ids_of(rows: Vec<serde_json::Map<String, Value>>) -> Vec<String> {
    rows.into_iter()
        .filter_map(|mut row| match row.remove("id") {
            Some(Value::String(id)) => Some(id),
            _ => None,
        })
        .collect()
}
