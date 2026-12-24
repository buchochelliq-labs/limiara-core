//! A workspace of 20,000 records, 3,000 or more of them in the recycle bin,
//! and a member who sees few (ADR 0056 §3). Written straight into the
//! store's tables: through the engine it would take minutes.

use super::one_bin::everything;
use super::{body, caller, context, field, object, service, ADMIN_PERMISSIONS};
use platform_objects::query::bin::{BinGroup, BinPlan, BinScope, BinSort};
use platform_objects::*;
use serde_json::json;
use std::fmt::Write;
use std::sync::Arc;
use std::time::{Duration, Instant};
use uuid::Uuid;

pub struct BigWorkspace {
    tenant: Uuid,
    store: Arc<dyn ObjectStore>,
    pub few: Uuid,
    role: Uuid,
    other: Uuid,
    /// account, case, notice and line.
    objects: [Uuid; 4],
    link: Uuid,
    /// Live, and in the bin.
    samples: [[Record; 2]; 4],
    next: u64,
    /// One in this many of the bin was deleted by the member who sees few.
    mine: u64,
}

/// Rows in the bin that the member sees: three cases, and the lines of
/// their two accounts.
pub const SEEN: usize = 5;

impl BigWorkspace {
    pub async fn new(store: &Arc<dyn ObjectStore>, tenant: Uuid) -> Self {
        let other = Uuid::now_v7();
        let admin = service(store, caller(tenant, other, &ADMIN_PERMISSIONS, &[]));
        let role = Uuid::now_v7();
        let names = ["account", "case", "notice", "line"];
        let mut objects = Vec::new();
        for name in names {
            let mut definition = object(name, name);
            if name != "notice" {
                definition.sharing_model = Some(SharingModel::Private);
            }
            let made = admin
                .create_object(definition, context())
                .await
                .expect(name);
            objects.push(made.id);
        }
        let mut master = field("of", FieldType::MasterDetail);
        master.reference_object = Some("custom:account".into());
        let link = admin
            .create_field("custom:line", master, context())
            .await
            .expect("master")
            .id;
        for name in ["account", "case", "line"] {
            let read = AccessFlags {
                read: true,
                delete: true,
                ..AccessFlags::default()
            };
            admin
                .set_object_permission(&format!("custom:{name}"), role, read, context())
                .await
                .expect("members");
        }
        let account = admin
            .create_record(
                "custom:account",
                &body(json!({"name": "Sample"})),
                context(),
            )
            .await
            .expect("account");
        let mut samples = Vec::new();
        for name in names {
            let api_name = format!("custom:{name}");
            let mut values = json!({"name": "Sample"});
            if name == "line" {
                values["custom:of"] = json!(account.public_id);
            }
            let live = admin
                .create_record(&api_name, &body(values.clone()), context())
                .await
                .expect(name);
            let gone = admin
                .create_record(&api_name, &body(values), context())
                .await
                .expect(name);
            let gone = admin
                .delete_record(&api_name, &gone.public_id, gone.version, context())
                .await
                .expect(name);
            samples.push([live, gone]);
        }
        Self {
            tenant,
            store: store.clone(),
            few: Uuid::now_v7(),
            role,
            other,
            objects: objects.try_into().expect("four"),
            link,
            samples: samples.try_into().expect("four"),
            next: 0,
            mine: 1,
        }
    }

    /// Statements filling the workspace with `live` live records and about
    /// `binned` in the bin.
    pub fn fill(
        &mut self,
        columns: &[String],
        uuid: &str,
        time: &str,
        live: usize,
        binned: usize,
    ) -> Vec<String> {
        let mut out = Vec::new();
        self.mine = u64::try_from(binned / 60).expect("a size").max(1);
        let owners = |mine: usize, count: usize, few: Uuid, other: Uuid| -> Vec<Uuid> {
            // Many are spread among the other's, as members' records are.
            let every = if mine < 100 { 1 } else { count / mine };
            (0..count)
                .map(|at| {
                    let own = at % every == 0 && at / every < mine;
                    if own {
                        few
                    } else {
                        other
                    }
                })
                .collect()
        };
        let (few, other) = (self.few, self.other);
        let to =
            |columns: &[String], this: &mut Self, out: &mut Vec<String>, kind, gone, owners| {
                this.copy(out, columns, uuid, time, kind, gone, owners, &[], &[])
            };
        let accounts = to(
            columns,
            self,
            &mut out,
            0,
            false,
            owners(2, live / 4, few, other),
        );
        to(
            columns,
            self,
            &mut out,
            1,
            false,
            owners(800, live / 8, few, other),
        );
        to(
            columns,
            self,
            &mut out,
            2,
            false,
            owners(0, live / 8, few, other),
        );
        let halls = to(
            columns,
            self,
            &mut out,
            0,
            true,
            owners(0, binned / 6, few, other),
        );
        to(
            columns,
            self,
            &mut out,
            1,
            true,
            owners(3, binned / 3, few, other),
        );
        to(
            columns,
            self,
            &mut out,
            2,
            true,
            owners(0, binned / 6, few, other),
        );
        let masters = |count: usize| -> Vec<Uuid> {
            (0..count).map(|at| accounts[at % accounts.len()]).collect()
        };
        for (gone, count) in [(false, live / 2), (true, binned / 3)] {
            let of = masters(count);
            self.copy(
                &mut out,
                columns,
                uuid,
                time,
                3,
                gone,
                owners(0, count, few, other),
                &of,
                if gone { &halls } else { &[] },
            );
        }
        out
    }

    #[allow(clippy::too_many_arguments)]
    fn copy(
        &mut self,
        out: &mut Vec<String>,
        columns: &[String],
        uuid: &str,
        time: &str,
        kind: usize,
        gone: bool,
        owners: Vec<Uuid>,
        masters: &[Uuid],
        // Went with these, of the other member, as a detail does with a
        // second master.
        with: &[Uuid],
    ) -> Vec<Uuid> {
        let from = self.samples[kind][usize::from(gone)].clone();
        let own = [
            "id",
            "public_id",
            "name",
            "name_key",
            "owner_id",
            "deleted_at",
            "deleted_by",
            "deleted_with",
        ];
        let rest: Vec<&str> = columns
            .iter()
            .map(String::as_str)
            .filter(|column| !own.contains(column))
            .collect();
        let rest = rest.join(", ");
        let mut made = Vec::new();
        for (start, chunk) in owners.chunks(500).enumerate() {
            let mut records = String::new();
            let mut references = String::new();
            for (at, owner) in chunk.iter().enumerate() {
                self.next += 1;
                // Scattered, as real ids and names are not in deletion order.
                let place = self.next * 7_919 % 1_000_003;
                let id = Uuid::from_u128(
                    self.tenant.as_u128() ^ (u128::from(self.next) << 70) ^ u128::from(place),
                );
                let public = format!("{}{:0>13}zz", &from.public_id[..3], self.next);
                let deleted = from.deleted_at.map_or("NULL".to_owned(), |at| {
                    let at = at - chrono::TimeDelta::seconds(i64::try_from(place).expect("place"));
                    format!(
                        "'{}'{time}",
                        at.to_rfc3339_opts(chrono::SecondsFormat::Micros, true)
                    )
                });
                // As many by the member who sees few, however large the bin.
                let by = match from.deleted_at {
                    None => format!("NULL{uuid}"),
                    Some(_) if self.next.is_multiple_of(self.mine) => {
                        format!("'{}'{uuid}", self.few)
                    }
                    Some(_) => format!("'{}'{uuid}", self.other),
                };
                let went = match with.get((start * 500 + at) % with.len().max(1)) {
                    Some(root) => format!("'{root}'{uuid}"),
                    None => format!("NULL{uuid}"),
                };
                let comma = if at == 0 { "" } else { ", " };
                let _ = write!(
                    records,
                    "{comma}('{id}'{uuid}, '{public}', 'Bulk {place}', 'bulk {place}', \
                     '{owner}'{uuid}, {deleted}{cast}, {by}, {went})",
                    cast = if from.deleted_at.is_none() { time } else { "" }
                );
                if let Some(master) = masters.get(start * 500 + at) {
                    let _ = write!(
                        references,
                        "{comma}('{}'{uuid}, '{}'{uuid}, '{id}'{uuid}, '{master}'{uuid})",
                        self.tenant, self.link
                    );
                }
                made.push(id);
            }
            out.push(format!(
                "INSERT INTO records (id, public_id, name, name_key, owner_id, deleted_at, deleted_by, \
                 deleted_with, {rest}) \
                 SELECT v.column1, v.column2, v.column3, v.column4, v.column5, v.column6, \
                 v.column7, v.column8, {rest} \
                 FROM records CROSS JOIN (VALUES {records}) v WHERE id = '{}'{uuid}",
                from.id
            ));
            if !references.is_empty() {
                out.push(format!(
                    "INSERT INTO record_references (tenant_id, field_id, record_id, target_id) \
                     VALUES {references}"
                ));
            }
        }
        made
    }

    /// What the engine makes of the member who sees few.
    pub fn scope(&self) -> BinScope {
        let [account, case, _, _] = self.objects;
        BinScope {
            open: Vec::new(),
            everything: false,
            groups: [(
                vec![self.few],
                BinGroup {
                    objects: vec![account, case],
                    fields: vec![self.link],
                    masters: vec![account],
                },
            )]
            .into(),
            user_id: self.few,
            role_ids: vec![self.role],
        }
    }

    /// The reads of the member who sees few, by name.
    pub fn plans(&self) -> Vec<(String, BinPlan)> {
        let mut plans = Vec::new();
        for sort in [BinSort::Latest, BinSort::Oldest, BinSort::Name] {
            for search in [None, Some("bulk".to_owned())] {
                for deleted_by in [None, Some(self.few)] {
                    let name = format!("{sort:?} {search:?} {}", deleted_by.is_some());
                    let mut plan = self.first_page(self.scope(), sort, deleted_by);
                    if search.is_some() {
                        plan.window = BIN_SEARCH_WINDOW;
                    }
                    plan.search = search.clone();
                    plans.push((name, plan));
                }
            }
        }
        plans
    }

    fn first_page(&self, scope: BinScope, sort: BinSort, deleted_by: Option<Uuid>) -> BinPlan {
        BinPlan {
            seen: scope.clone(),
            scope,
            deleted_by,
            search: None,
            sort,
            after: None,
            limit: 50,
            window: 50,
        }
    }

    /// The read each of the bin's indexes is there for, with the index: of
    /// the member who sees few, of one who reads every record, and of one
    /// who reads every record of some objects.
    pub fn index_reads(&self) -> Vec<(&'static str, BinPlan)> {
        let [account, case, notice, line] = self.objects;
        let every = BinScope {
            open: vec![account, case, notice, line],
            everything: true,
            groups: Default::default(),
            ..self.scope()
        };
        let some = BinScope {
            open: vec![notice],
            ..self.scope()
        };
        vec![
            (
                "records_bin_owner_idx",
                self.first_page(self.scope(), BinSort::Latest, None),
            ),
            (
                "records_bin_deleter_idx",
                self.first_page(every.clone(), BinSort::Latest, Some(self.few)),
            ),
            (
                "records_bin_name_idx",
                self.first_page(every, BinSort::Name, None),
            ),
            (
                "records_bin_object_name_idx",
                self.first_page(some, BinSort::Name, None),
            ),
        ]
    }

    /// Lists, searches and types through the engine, as a member who sees
    /// few, one who sees every record, and an administrator. Prints how long
    /// each took and fails when one is out of all proportion.
    pub async fn check(&self, binned: usize) {
        let few = service(
            &self.store,
            caller(self.tenant, self.few, &[], &[self.role]),
        );
        let viewer = service(
            &self.store,
            caller(
                self.tenant,
                Uuid::now_v7(),
                &[RECORDS_VIEW_ALL_PERMISSION],
                &[],
            ),
        );
        let admin = service(
            &self.store,
            caller(self.tenant, self.other, &ADMIN_PERMISSIONS, &[]),
        );
        let found = few.bin_records(everything()).await.expect("few").rows;
        assert_eq!(found.len(), SEEN);
        let types = few.bin_types().await.expect("types");
        assert_eq!(
            types.iter().map(|kind| &kind.object).collect::<Vec<_>>(),
            ["custom:case", "custom:line"]
        );
        // Owns nearly everything, so their lines are found through thousands
        // of masters.
        let owner = service(
            &self.store,
            caller(self.tenant, self.other, &[], &[self.role]),
        );
        for (who, member) in [
            ("few", &few),
            ("owner", &owner),
            ("viewer", &viewer),
            ("admin", &admin),
        ] {
            let timed = |what: String, started: Instant| {
                let took = started.elapsed();
                println!("{binned} binned, {who}, {what}: {took:?}");
                assert!(took < Duration::from_secs(5), "{who} {what}: {took:?}");
            };
            let started = Instant::now();
            member.bin_types().await.expect("types");
            timed("types".into(), started);
            for sort in [BinSort::Latest, BinSort::Oldest, BinSort::Name] {
                let started = Instant::now();
                let page = member
                    .bin_records(BinRequest {
                        sort,
                        ..BinRequest::default()
                    })
                    .await
                    .expect("page");
                timed(format!("{sort:?}"), started);
                assert_eq!(page.rows.len(), if who == "few" { SEEN } else { 50 });
                assert_eq!(page.next_cursor.is_some(), who != "few");
            }
            for search in ["bulk 12", "nothing at all"] {
                let started = Instant::now();
                member
                    .bin_records(BinRequest {
                        search: Some(search.into()),
                        ..BinRequest::default()
                    })
                    .await
                    .expect("search");
                timed(format!("search {search:?}"), started);
            }
            let started = Instant::now();
            member
                .bin_records(BinRequest {
                    deleted_by_me: true,
                    ..BinRequest::default()
                })
                .await
                .expect("mine");
            timed("deleted by me".into(), started);
            let started = Instant::now();
            member
                .bin_records(BinRequest {
                    object: Some("custom:line".into()),
                    ..BinRequest::default()
                })
                .await
                .expect("type");
            timed("one type".into(), started);
        }
        // A search looks through 5,000 visible rows, then answers what it
        // found and where to go on, and going on finds the rest.
        if binned > BIN_SEARCH_WINDOW as usize {
            let request = BinRequest {
                search: Some("nothing at all".into()),
                ..BinRequest::default()
            };
            let first = viewer.bin_records(request.clone()).await.expect("first");
            assert!(first.rows.is_empty() && first.next_cursor.is_some());
            let second = viewer
                .bin_records(BinRequest {
                    cursor: first.next_cursor,
                    ..request.clone()
                })
                .await
                .expect("second");
            assert!(second.rows.is_empty() && second.next_cursor.is_none());
            // The member who sees few learns nothing from it.
            let few = few.bin_records(request).await.expect("few");
            assert!(few.rows.is_empty() && few.next_cursor.is_none());
        }
    }
}
