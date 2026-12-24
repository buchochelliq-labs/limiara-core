//! The plans SQLite chooses for the queries a device runs most (#312,
//! #313). A device's database has no statistics (`ANALYZE` never runs on
//! it), so SQLite plans from the SQL and the indexes alone: these tests pin
//! that a selective condition or a search term drives the query, rather
//! than every record of the object being read and probed.

mod conformance;

use platform_objects::query::bin;
use platform_objects::query::plan::{
    Column, Keyset, Op, Param, PivotKind, Predicate, RecordPlan, Scope, Semi, SortKey, Source, Test,
};
use platform_objects::query::sql::{self, Dialect, Rendered};
use platform_objects::search::SearchPlan;
use platform_objects::store::sqlite::{
    bin_removal_reads, recycle_bin_reads, SqliteObjectStore, SQLITE_MIGRATIONS,
};
use platform_objects::{ObjectStore, RecordStatus};
use platform_storage::sqlite::{SqliteTenantDatabases, KERNEL_TENANT_MIGRATIONS};
use sqlx::sqlite::{SqlitePool, SqlitePoolOptions};
use sqlx::Row;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use uuid::Uuid;

const TENANT: Uuid = Uuid::from_u128(1);
const OBJECT: Uuid = Uuid::from_u128(2);
const STAGE: Uuid = Uuid::from_u128(3);
const VALUE: Uuid = Uuid::from_u128(4);

async fn database() -> SqlitePool {
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .expect("database");
    // In the order every workspace file gets them.
    for migration in KERNEL_TENANT_MIGRATIONS.iter().chain(SQLITE_MIGRATIONS) {
        sqlx::raw_sql(migration.sql)
            .execute(&pool)
            .await
            .unwrap_or_else(|error| panic!("{}: {error}", migration.id));
    }
    pool
}

async fn plan(pool: &SqlitePool, rendered: &Rendered) -> Vec<String> {
    let explain = format!("EXPLAIN QUERY PLAN {}", rendered.sql);
    let mut query = sqlx::query(&explain);
    for param in &rendered.params {
        query = match param {
            Param::Text(text) => query.bind(text.clone()),
            Param::Number(number) => query.bind(*number),
            Param::Int(number) => query.bind(*number),
            Param::Time(time) => query.bind(time.to_rfc3339()),
            Param::Uuid(id) => query.bind(id.to_string()),
        };
    }
    query
        .fetch_all(pool)
        .await
        .expect("plan")
        .iter()
        .map(|row| row.get::<String, _>("detail"))
        .collect()
}

fn scope(predicate: Option<Predicate>) -> Scope {
    Scope {
        object_id: OBJECT,
        status: RecordStatus::Active,
        visibility: None,
        predicate,
    }
}

fn stage_is(stage: &str) -> Predicate {
    Predicate::Test {
        hops: Vec::new(),
        test: Test::Compare(
            Source::Pivot {
                field_id: STAGE,
                kind: PivotKind::Text,
            },
            Op::Eq,
            Param::Text(stage.into()),
        ),
    }
}

fn by_value(after: Option<Keyset>) -> RecordPlan {
    RecordPlan {
        scope: scope(Some(stage_is("proposal"))),
        sort: vec![
            SortKey {
                source: Source::Pivot {
                    field_id: VALUE,
                    kind: PivotKind::Number,
                },
                descending: true,
            },
            SortKey {
                source: Source::Column(Column::NameKey),
                descending: false,
            },
        ],
        after,
        fetch: 51,
    }
}

/// `WHERE stage = 'proposal' ORDER BY value DESC LIMIT 50`: the records
/// with a value come from the value's index in order, so the page stops
/// after 51 rows, each record found by its key. Nothing reads every record
/// of the object, or sorts every match.
#[tokio::test]
async fn a_sort_on_an_indexed_field_walks_its_index() {
    let pool = database().await;
    let (with_values, without) =
        sql::records_by_pivot(TENANT, &by_value(None)).expect("a pivot sort");
    let steps = plan(&pool, &with_values.expect("records with a value")).await;
    let text = steps.join("\n");
    assert!(
        steps[0].starts_with(
            "SEARCH k1 USING COVERING INDEX record_index_number_idx (tenant_id=? AND field_id=?"
        ),
        "{text}"
    );
    assert!(
        steps
            .iter()
            .any(|step| step
                == "SEARCH r USING INDEX sqlite_autoindex_records_1 (tenant_id=? AND id=?)"),
        "{text}"
    );
    assert!(
        steps
            .iter()
            .any(|step| step.contains("LIST SUBQUERY") && !step.contains("CORRELATED")),
        "{text}"
    );
    // Only ties on the value are sorted, by name and then id.
    assert!(
        !steps
            .iter()
            .any(|step| step == "USE TEMP B-TREE FOR ORDER BY"),
        "{text}"
    );
    // The records without a value come after, when the page is short.
    let steps = plan(&pool, &without).await;
    assert!(
        steps.iter().any(|step| step.contains("LEFT-JOIN")),
        "{}",
        steps.join("\n")
    );
    // A page after the records with a value reads only those without.
    let (with_values, _) = sql::records_by_pivot(
        TENANT,
        &by_value(Some(Keyset {
            values: vec![None, Some(Param::Text("ada".into()))],
            id: Uuid::from_u128(7),
        })),
    )
    .expect("a pivot sort");
    assert!(with_values.is_none());
    // Sorting on a column keeps the single query.
    let mut by_name = by_value(None);
    by_name.sort.remove(0);
    assert!(sql::records_by_pivot(TENANT, &by_name).is_none());
}

/// A condition on an indexed field is a list read from its index once,
/// not a probe correlated with every record.
#[tokio::test]
async fn a_condition_on_an_indexed_field_is_read_once() {
    let pool = database().await;
    let mut by_name = by_value(None);
    by_name.sort.remove(0);
    let steps = plan(&pool, &sql::records(Dialect::Sqlite, TENANT, &by_name)).await;
    let text = steps.join("\n");
    assert!(
        steps
            .iter()
            .any(|step| step.contains("LIST SUBQUERY") && !step.contains("CORRELATED")),
        "{text}"
    );
    assert!(
        steps.iter().any(|step| step
            .contains("record_index_text_idx (tenant_id=? AND field_id=? AND text_value=?)")),
        "{text}"
    );
}

/// `id IN (SELECT lookup FROM relationship WHERE ...)` (ADR 0045 E1) is a
/// list read once, through the relationship's own condition, not a probe
/// correlated with every record.
#[tokio::test]
async fn a_subquery_is_read_once() {
    let pool = database().await;
    let semi = Predicate::Semi {
        hops: Vec::new(),
        source: Source::Column(Column::PublicId),
        semi: Box::new(Semi {
            object_id: Uuid::from_u128(5),
            visibility: None,
            select: Source::Reference {
                field_id: Uuid::from_u128(6),
            },
            predicate: Some(stage_is("current")),
        }),
    };
    let mut plan_by_name = by_value(None);
    plan_by_name.sort.remove(0);
    plan_by_name.scope = scope(Some(semi));
    let rendered = sql::records(Dialect::Sqlite, TENANT, &plan_by_name);
    let steps = plan(&pool, &rendered).await;
    let text = steps.join("\n");
    assert!(
        steps.iter().any(|step| step.contains("LIST SUBQUERY")),
        "{text}"
    );
    assert!(
        !steps.iter().any(|step| step.contains("CORRELATED")),
        "{text}"
    );
}

/// Search reads the records its terms matched, each by its key, never
/// every record of the object.
#[tokio::test]
async fn search_starts_from_the_matched_terms() {
    let pool = database().await;
    for terms in [vec!["ritchie"], vec!["ada", "lovelace"]] {
        let rendered = sql::search(
            Dialect::Sqlite,
            TENANT,
            &SearchPlan {
                terms: terms.iter().map(|term| (*term).to_owned()).collect(),
                scopes: vec![
                    scope(None),
                    Scope {
                        object_id: Uuid::from_u128(9),
                        ..scope(None)
                    },
                ],
                per_object: 5,
            },
        );
        let steps = plan(&pool, &rendered).await;
        let text = steps.join("\n");
        assert!(
            steps.iter().any(|step| step.starts_with(
                "SEARCH r USING INDEX sqlite_autoindex_records_1 (tenant_id=? AND id=?)"
            )),
            "{text}"
        );
        assert!(
            !steps.iter().any(
                |step| step.starts_with("SEARCH r USING INDEX records_object") || step == "SCAN r"
            ),
            "read every record of the object:\n{text}"
        );
    }
}

/// Undelete reads the details deleted with a record through their index,
/// not by walking every record in id order.
#[tokio::test]
async fn the_details_deleted_with_a_record_are_found_by_index() {
    let pool = database().await;
    // As `SqliteObjectStore::deleted_with` reads them.
    let steps: Vec<String> = sqlx::query(
        "EXPLAIN QUERY PLAN SELECT id FROM records WHERE tenant_id = ?1 AND deleted_with = ?2 \
         AND deleted_at IS NOT NULL ORDER BY id",
    )
    .bind(TENANT.to_string())
    .bind(Uuid::from_u128(5).to_string())
    .fetch_all(&pool)
    .await
    .expect("plan")
    .iter()
    .map(|row| row.get::<String, _>("detail"))
    .collect();
    assert_eq!(
        steps,
        ["SEARCH records USING INDEX records_deleted_with_idx (tenant_id=? AND deleted_with=?)"]
    );
}

/// The recycle bin's reads follow ties between records through both ends of
/// `record_references`, never reading it, or every record, from end to end:
/// it holds a row for each reference of the whole workspace (ADR 0055 §5).
#[tokio::test]
async fn ties_in_the_recycle_bin_are_found_by_index() {
    let pool = database().await;
    for read in recycle_bin_reads() {
        let steps: Vec<String> = sqlx::query(&format!("EXPLAIN QUERY PLAN {read}"))
            .bind(TENANT.to_string())
            .bind("[]")
            .fetch_all(&pool)
            .await
            .expect("plan")
            .iter()
            .map(|row| row.get::<String, _>("detail"))
            .collect();
        let text = steps.join("\n");
        let ties: Vec<&String> = steps
            .iter()
            .filter(|step| step.contains("record_references") || step.starts_with("SCAN l"))
            .collect();
        assert!(ties.len() >= 2, "{text}");
        for step in ties {
            assert!(
                step.contains("record_references_record_idx (record_id=? AND tenant_id=?")
                    || step.contains("record_references_target_idx (tenant_id=? AND target_id=?"),
                "{step} in\n{text}"
            );
        }
        assert!(
            !steps.iter().any(|step| {
                let named = ["records", "r", "n", "f"].map(|name| format!("SCAN {name}"));
                named
                    .iter()
                    .any(|scan| step == scan || step.starts_with(&format!("{scan} ")))
            }),
            "{text}"
        );
    }
}

/// The index by record does not draw a read of what points to a record, in
/// the order of the records, into walking every reference in that order.
#[tokio::test]
async fn what_points_to_a_record_is_still_found_by_the_record() {
    let pool = database().await;
    // As `SqliteObjectStore::referencing_all` reads it at each purge.
    let steps: Vec<String> = sqlx::query(
        "EXPLAIN QUERY PLAN SELECT field_id, record_id FROM record_references \
         WHERE tenant_id = ?1 AND target_id = ?2 ORDER BY record_id, field_id",
    )
    .bind(TENANT.to_string())
    .bind(VALUE.to_string())
    .fetch_all(&pool)
    .await
    .expect("plan")
    .iter()
    .map(|row| row.get::<String, _>("detail"))
    .collect();
    assert!(
        steps[0].ends_with("record_references_target_idx (tenant_id=? AND target_id=?)"),
        "{steps:?}"
    );
}

/// Twice the workspace takes about twice the work, counted in steps of
/// SQLite's own machine, so a slow computer changes nothing.
#[test]
fn the_recycle_bins_reads_grow_with_the_workspace_and_not_with_its_square() {
    conformance::on_large_stack(|| async {
        for tied in [true, false] {
            let small = steps_of_a_big_bin(300, 2_500, tied).await;
            let large = steps_of_a_big_bin(600, 5_000, tied).await;
            for (small, large) in small.iter().zip(&large) {
                assert!(*large < small * 3, "tied {tied}: {small} then {large}");
                assert!(*large < 1_000_000, "tied {tied}: {large}");
            }
        }
    });
}

async fn steps_of_a_big_bin(binned: usize, live: usize, tied: bool) -> Vec<u64> {
    let directory = tempfile::tempdir().expect("dir");
    let files = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(files.clone()));
    let mut big = conformance::big_bin::BigBin::new(&store, TENANT).await;
    let pool = files.pool(TENANT).await.expect("pool");
    let columns: Vec<String> = sqlx::query_scalar("SELECT name FROM pragma_table_info('records')")
        .fetch_all(&pool)
        .await
        .expect("columns");
    for statement in big.copies(&columns, "", live, binned, tied) {
        sqlx::query(&statement)
            .execute(&pool)
            .await
            .expect("copies");
    }
    let mut connection = pool.acquire().await.expect("connection");
    let steps = Arc::new(AtomicU64::new(0));
    let count = steps.clone();
    connection
        .lock_handle()
        .await
        .expect("handle")
        .set_progress_handler(100, move || {
            count.fetch_add(100, Ordering::Relaxed);
            true
        });
    let ids = serde_json::to_string(&big.binned_ids()).expect("ids");
    let mut taken = Vec::new();
    for (read, second) in recycle_bin_reads()
        .iter()
        .zip([None, None, Some(ids.as_str())])
    {
        steps.store(0, Ordering::Relaxed);
        let mut query = sqlx::query(read).bind(TENANT.to_string());
        if read.contains("?2") {
            query = query.bind(second);
        }
        query.fetch_all(&mut *connection).await.expect("read");
        taken.push(steps.load(Ordering::Relaxed));
    }
    taken
}

/// The one recycle bin is read from what the member sees (ADR 0056 §3): each
/// read by the index made for it, and none by walking the bin or every
/// record.
#[test]
fn the_one_recycle_bin_costs_a_member_what_they_see_and_not_its_size() {
    conformance::on_large_stack(|| async {
        let small = steps_of_the_one_bin(17_000, 3_000).await;
        let large = steps_of_the_one_bin(17_000, 9_000).await;
        for ((name, small), (_, large)) in small.iter().zip(&large) {
            println!("{name}: {small} then {large} steps");
            assert!(*large < 5_000, "{name}: {large}");
            // Three times the bin, the same work for the same rows. SQLite
            // reports its steps in uneven strides, hence the margin.
            assert!(*large <= small + 1_000, "{name}: {small} then {large}");
        }
    });
}

async fn steps_of_the_one_bin(live: usize, binned: usize) -> Vec<(String, u64)> {
    let directory = tempfile::tempdir().expect("dir");
    let files = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(files.clone()));
    let mut big = conformance::big_workspace::BigWorkspace::new(&store, TENANT).await;
    let pool = files.pool(TENANT).await.expect("pool");
    let columns: Vec<String> = sqlx::query_scalar("SELECT name FROM pragma_table_info('records')")
        .fetch_all(&pool)
        .await
        .expect("columns");
    for statement in big.fill(&columns, "", "", live, binned) {
        sqlx::query(&statement).execute(&pool).await.expect("fill");
    }
    big.check(binned).await;
    let mut reads: Vec<(String, Rendered)> = big
        .plans()
        .into_iter()
        .map(|(name, plan)| (name, bin::page(Dialect::Sqlite, TENANT, &plan)))
        .collect();
    reads.push((
        "types".into(),
        bin::types(Dialect::Sqlite, TENANT, &big.scope()),
    ));
    // Every index the bin is read by earns its place.
    for (index, read) in big.index_reads() {
        let read = bin::page(Dialect::Sqlite, TENANT, &read);
        let steps = plan(&pool, &read).await;
        assert!(
            steps.iter().any(|step| step.contains(index)),
            "{index}: {steps:?}"
        );
    }
    let mut taken = Vec::new();
    for (name, read) in reads {
        for step in plan(&pool, &read).await {
            // Tables, by the names the reads give them; the rows found so
            // far have others.
            assert!(
                !["r", "m", "l", "s", "p", "o"].iter().any(|table| {
                    let scan = format!("SCAN {table}");
                    step == scan || step.starts_with(&format!("{scan} "))
                }),
                "{name}: {step}"
            );
            assert!(
                !step.contains("records_tenant_bin_idx") && !step.contains("records_bin_name_idx"),
                "{name} walks the bin: {step}"
            );
        }
        taken.push((name, steps_of(&pool, &read).await));
    }
    taken
}

async fn steps_of(pool: &SqlitePool, read: &Rendered) -> u64 {
    let mut connection = pool.acquire().await.expect("connection");
    let steps = Arc::new(AtomicU64::new(0));
    let count = steps.clone();
    connection
        .lock_handle()
        .await
        .expect("handle")
        .set_progress_handler(10, move || {
            count.fetch_add(10, Ordering::Relaxed);
            true
        });
    let mut query = sqlx::query(&read.sql);
    for param in &read.params {
        query = match param {
            Param::Text(text) => query.bind(text.clone()),
            Param::Number(number) => query.bind(*number),
            Param::Int(number) => query.bind(*number),
            Param::Time(time) => query.bind(time.to_rfc3339()),
            Param::Uuid(id) => query.bind(id.to_string()),
        };
    }
    query.fetch_all(&mut *connection).await.expect("read");
    connection
        .lock_handle()
        .await
        .expect("handle")
        .remove_progress_handler();
    steps.load(Ordering::Relaxed)
}

/// The reads of deleting for good cost what the bin holds, however many
/// records are live, and a workspace of 20,000 records with 3,000 in the
/// bin empties (ADR 0056 §5).
#[test]
fn emptying_the_bin_costs_what_is_in_it_and_not_the_workspace() {
    conformance::on_large_stack(|| async {
        let few = steps_of_emptying([2_000, 3_000, 0], None).await;
        let many = steps_of_emptying([17_000, 3_000, 0], Some(3_003)).await;
        for (few, many) in few.iter().zip(&many) {
            println!("{few} then {many} steps");
            assert!(*many < few + few / 10 + 1_000, "{few} then {many}");
            assert!(*many < 1_000_000, "{many}");
        }
        // And where all of them belong to one record, which takes them with
        // it.
        steps_of_emptying([17_000, 0, 3_000], Some(3_003)).await;
    });
}

async fn steps_of_emptying(sizes: [usize; 3], going: Option<i64>) -> Vec<u64> {
    let directory = tempfile::tempdir().expect("dir");
    let files = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(files.clone()));
    let mut big = conformance::big_bin::BigBin::new(&store, TENANT).await;
    let pool = files.pool(TENANT).await.expect("pool");
    let columns: Vec<String> = sqlx::query_scalar("SELECT name FROM pragma_table_info('records')")
        .fetch_all(&pool)
        .await
        .expect("columns");
    for statement in big.bin_to_empty(&columns, "", sizes) {
        sqlx::query(&statement)
            .execute(&pool)
            .await
            .expect("copies");
    }
    let window: Vec<String> = sqlx::query_scalar(
        "SELECT id FROM records WHERE deleted_at IS NOT NULL ORDER BY deleted_at DESC, id LIMIT 500",
    )
    .fetch_all(&pool)
    .await
    .expect("window");
    let mut connection = pool.acquire().await.expect("connection");
    let steps = Arc::new(AtomicU64::new(0));
    let count = steps.clone();
    connection
        .lock_handle()
        .await
        .expect("handle")
        .set_progress_handler(100, move || {
            count.fetch_add(100, Ordering::Relaxed);
            true
        });
    let window = serde_json::to_string(&window).expect("ids");
    let mut taken = Vec::new();
    for (read, second) in bin_removal_reads()
        .iter()
        .zip(["9999-01-01T00:00:00.000000Z", window.as_str()])
    {
        steps.store(0, Ordering::Relaxed);
        sqlx::query(read)
            .bind(TENANT.to_string())
            .bind(second)
            .fetch_all(&mut *connection)
            .await
            .expect("read");
        taken.push(steps.load(Ordering::Relaxed));
    }
    connection
        .lock_handle()
        .await
        .expect("handle")
        .remove_progress_handler();
    drop(connection);
    if let Some(going) = going {
        conformance::big_bin::empties(store, TENANT, going).await;
    }
    taken
}
