//! The plans SQLite chooses for the queries a device runs most (#312,
//! #313). A device's database has no statistics (`ANALYZE` never runs on
//! it), so SQLite plans from the SQL and the indexes alone: these tests pin
//! that a selective condition or a search term drives the query, rather
//! than every record of the object being read and probed.

use platform_objects::query::plan::{
    Column, Keyset, Op, Param, PivotKind, Predicate, RecordPlan, Scope, Semi, SortKey, Source, Test,
};
use platform_objects::query::sql::{self, Dialect, Rendered};
use platform_objects::search::SearchPlan;
use platform_objects::store::sqlite::SQLITE_MIGRATIONS;
use platform_objects::RecordStatus;
use sqlx::sqlite::{SqlitePool, SqlitePoolOptions};
use sqlx::Row;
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
    for migration in SQLITE_MIGRATIONS {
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
