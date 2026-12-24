//! Workspaces with thousands of records, for how the recycle bin's reads
//! grow (ADR 0055 §5). Written straight into the store's tables: creating
//! them through the engine would take minutes.

use super::{body, caller, context, field, object, service, ADMIN_PERMISSIONS};
use platform_objects::*;
use serde_json::json;
use std::fmt::Write;
use std::sync::Arc;
use uuid::Uuid;

pub const PLUGIN: &str = "example.tracker";
const TICKET: &str = "example.tracker:ticket";
const PROJECT: &str = "custom:project";
const BOOKING: &str = "custom:booking";

/// The records to copy, all of one workspace with a plugin turned off.
pub struct BigBin {
    tenant: Uuid,
    /// `booking.ticket` and `booking.project`, both master-detail.
    fields: [Uuid; 2],
    /// A live booking between a live ticket and a live project.
    live: [Record; 3],
    /// The same in the bin.
    tied: [Record; 3],
    /// A booking and its project in the bin, tied to no ticket: the other
    /// master is a project too, in an object of its own.
    free: [Record; 3],
    free_fields: [Uuid; 2],
    next: u64,
}

impl BigBin {
    /// Makes one record of each kind through the engine.
    pub async fn new(store: &Arc<dyn ObjectStore>, tenant: Uuid) -> Self {
        let admin = service(
            store,
            caller(tenant, Uuid::now_v7(), &ADMIN_PERMISSIONS, &[]),
        );
        let installer = service(
            store,
            ObjectCaller::plugin_installer(tenant, Uuid::now_v7(), PLUGIN),
        );
        installer
            .install_plugin_objects(&super::plugin_objects::fixture(), context())
            .await
            .expect("install");
        installer
            .resume_plugin_objects(PLUGIN, context())
            .await
            .expect("on");
        for (name, label) in [
            ("project", "Project"),
            ("site", "Site"),
            ("booking", "Booking"),
            ("shift", "Shift"),
        ] {
            admin
                .create_object(object(name, label), context())
                .await
                .expect(name);
        }
        let mut ids = Vec::new();
        for (detail, name, target) in [
            (BOOKING, "ticket", TICKET),
            (BOOKING, "project", PROJECT),
            ("custom:shift", "site", "custom:site"),
            ("custom:shift", "project", PROJECT),
        ] {
            let mut master = field(name, FieldType::MasterDetail);
            master.reference_object = Some(target.into());
            ids.push(
                admin
                    .create_field(detail, master, context())
                    .await
                    .expect(detail)
                    .id,
            );
        }
        let trio = |other: &'static str, key: &'static str, detail: &'static str| {
            let admin = admin.clone();
            async move {
                let add = |object: &'static str, values| {
                    let admin = admin.clone();
                    async move {
                        admin
                            .create_record(object, &body(values), context())
                            .await
                            .expect(object)
                    }
                };
                let master = add(other, json!({"name": "Other"})).await;
                let project = add(PROJECT, json!({"name": "Roof"})).await;
                let detail = add(
                    detail,
                    json!({"name": "Van", key: master.public_id, "custom:project": project.public_id}),
                )
                .await;
                [master, project, detail]
            }
        };
        let live = trio(TICKET, "custom:ticket", BOOKING).await;
        let tied = trio(TICKET, "custom:ticket", BOOKING).await;
        let free = trio("custom:site", "custom:site", "custom:shift").await;
        for (object, record) in [
            (PROJECT, &tied[1]),
            (TICKET, &tied[0]),
            (PROJECT, &free[1]),
            ("custom:site", &free[0]),
        ] {
            admin
                .delete_record(object, &record.public_id, record.version, context())
                .await
                .expect("delete");
        }
        installer
            .suspend_plugin_objects(PLUGIN, context())
            .await
            .expect("off");
        Self {
            tenant,
            fields: [ids[0], ids[1]],
            live,
            tied,
            free,
            free_fields: [ids[2], ids[3]],
            next: 0,
        }
    }

    /// The binned details made so far, and one tied to nothing hidden.
    pub fn binned_ids(&self) -> Vec<Uuid> {
        vec![
            self.tied[2].id,
            self.tied[1].id,
            self.free[2].id,
            self.free[1].id,
        ]
    }

    /// Statements copying `live` live bookings, and `binned` more details
    /// into the bin, tied to the plugin's records or not. `columns` are those
    /// of `records`.
    pub fn copies(
        &mut self,
        columns: &[String],
        uuid: &str,
        live: usize,
        binned: usize,
        tied: bool,
    ) -> Vec<String> {
        let mut statements = Vec::new();
        let [ticket, project, booking] = self.live.clone();
        self.copy(
            &mut statements,
            columns,
            uuid,
            &booking,
            self.fields,
            live,
            [ticket.id, project.id],
        );
        let ([other, project, detail], fields) = if tied {
            (self.tied.clone(), self.fields)
        } else {
            (self.free.clone(), self.free_fields)
        };
        self.copy(
            &mut statements,
            columns,
            uuid,
            &detail,
            fields,
            binned,
            [other.id, project.id],
        );
        statements
    }

    /// Statements copying `live` live bookings, and into the bin `loose`
    /// projects tied to nothing and `details` bookings of one master.
    pub fn bin_to_empty(
        &mut self,
        columns: &[String],
        uuid: &str,
        [live, loose, details]: [usize; 3],
    ) -> Vec<String> {
        let mut statements = self.copies(columns, uuid, live, details, false);
        let project = self.free[1].clone();
        self.copy(
            &mut statements,
            columns,
            uuid,
            &project,
            [Uuid::nil(); 2],
            loose,
            [],
        );
        statements
    }

    #[allow(clippy::too_many_arguments)]
    fn copy(
        &mut self,
        statements: &mut Vec<String>,
        columns: &[String],
        uuid: &str,
        from: &Record,
        fields: [Uuid; 2],
        count: usize,
        masters: impl IntoIterator<Item = Uuid> + Clone,
    ) {
        let rest: Vec<&str> = columns
            .iter()
            .map(String::as_str)
            .filter(|column| !["id", "public_id"].contains(column))
            .collect();
        let rest = rest.join(", ");
        let numbers: Vec<usize> = (0..count).collect();
        for chunk in numbers.chunks(500) {
            let mut records = String::new();
            let mut references = String::new();
            for _ in chunk {
                self.next += 1;
                let id = Uuid::from_u128(self.tenant.as_u128() ^ (u128::from(self.next) << 70));
                let public = format!("{}{:0>13}zz", &from.public_id[..3], self.next);
                let _ = write!(records, "{}('{id}'{uuid}, '{public}')", comma(&records));
                for (field, master) in fields.iter().zip(masters.clone()) {
                    let _ = write!(
                        references,
                        "{}('{}'{uuid}, '{field}'{uuid}, '{id}'{uuid}, '{master}'{uuid})",
                        comma(&references),
                        self.tenant
                    );
                }
            }
            statements.push(format!(
                "INSERT INTO records (id, public_id, {rest}) \
                 SELECT v.column1, v.column2, {rest} FROM records \
                 CROSS JOIN (VALUES {records}) v WHERE id = '{}'{uuid}",
                from.id
            ));
            if references.is_empty() {
                continue;
            }
            statements.push(format!(
                "INSERT INTO record_references (tenant_id, field_id, record_id, target_id) \
                 VALUES {references}"
            ));
        }
    }
}

fn comma(text: &str) -> &'static str {
    if text.is_empty() {
        ""
    } else {
        ", "
    }
}

/// A run removes the project, site and shift tied to nothing hidden, and
/// none of the `held` records.
pub async fn purges_only_what_is_free(store: Arc<dyn ObjectStore>, tenant: Uuid, held: usize) {
    let later = chrono::Utc::now() + chrono::TimeDelta::days(16);
    let done = purge_recycle_bin(
        store.clone(),
        tenant,
        later,
        std::time::Duration::from_secs(600),
    )
    .await
    .expect("purge");
    assert_eq!((done.purged, done.batches, done.complete), (3, 1, true));
    let mut tx = store.begin_read(tenant).await.expect("read");
    let left = tx
        .purge_candidates(later, None, 100_000)
        .await
        .expect("bin");
    assert_eq!(left.len(), held);
    assert_eq!(tx.held_in_bin().await.expect("held").len(), held);
}

/// Empties a bin holding `going` records and three held ones the way the
/// page does, and says how long each step took.
pub async fn empties(store: Arc<dyn ObjectStore>, tenant: Uuid, going: i64) -> usize {
    let admin = service(
        &store,
        caller(tenant, Uuid::now_v7(), &ADMIN_PERMISSIONS, &[]).in_person(),
    );
    let start = std::time::Instant::now();
    let asked = admin.ask_to_empty_bin().await.expect("question");
    println!("question {:?}: {:?}", start.elapsed(), asked.counts);
    assert_eq!((asked.counts.going, asked.counts.staying), (going, 3));
    let mut batch = BinBatch {
        cutoff: asked.cutoff,
        count: going,
        fingerprint: Some(asked.fingerprint.clone()),
        cursor: None,
    };
    let (mut batches, mut slowest, mut largest, mut deleted) = (0, Default::default(), 0, 0);
    let whole = std::time::Instant::now();
    loop {
        let start = std::time::Instant::now();
        let done = admin.empty_bin(&batch, context()).await.expect("batch");
        slowest = std::cmp::max(slowest, start.elapsed());
        largest = std::cmp::max(largest, done.deleted);
        batches += 1;
        deleted += done.deleted;
        batch.count = done.remaining;
        batch.cursor = done.next_cursor;
        if batch.cursor.is_none() {
            break;
        }
    }
    println!(
        "{deleted} records in {batches} batches, {:?}: the slowest {slowest:?}, the largest {largest}",
        whole.elapsed()
    );
    assert_eq!((deleted, batch.count), (going as u64, 0));
    batches
}
