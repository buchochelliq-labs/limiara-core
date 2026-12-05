//! What a local workspace costs on a device (ADR 0024, "Standalone
//! workspaces"): time, disk and the evidence it keeps, measured through
//! the bridge the web view calls, on the encrypted database the app uses.
//!
//! In the normal test run it fills a small workspace, so the measurement
//! keeps working. The `ios` workflow runs it in an iOS Simulator with a
//! release build and a realistic size, and turns the JSON it writes into
//! the job summary (`scripts/local-workspace-report.py`):
//!
//! - `LIMIARA_FOOTPRINT_RECORDS`: how many records to create (default 300);
//! - `LIMIARA_FOOTPRINT_REPORT`: where to write the JSON report;
//! - `LIMIARA_FOOTPRINT_PID`: where to write this process's id, so the
//!   script can sample its memory and CPU time from outside;
//! - `LIMIARA_FOOTPRINT_MARKS`: where to write when each action ran, one
//!   `action count begin_ns end_ns` line per stretch of it, so the battery
//!   estimate (`scripts/local-workspace-energy.py`) can cost each action;
//! - `LIMIARA_FOOTPRINT_IDLE_SECONDS`: how long to keep the workspace open
//!   with nothing to do, to measure what an idle open app costs (default 0).

use platform_device::{device_databases, Bridge, DeviceHost, LocalOwner, MemoryKeys, Workspace};
use platform_objects::store::sqlite::SqliteObjectStore;
use platform_storage::sqlite::SqliteTenantDatabases;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use uuid::Uuid;

const OBJECT: &str = "custom:client";
/// Samples per read measurement.
const READS: usize = 100;
/// Lock and unlock cycles measured with the workspace open.
const LOCKS: usize = 20;
/// The record count at which reads are measured first, before the full
/// size, to show how they grow.
const FIRST_CHECKPOINT: usize = 1_000;

const FIRST_NAMES: &[&str] = &[
    "Ada",
    "Grace",
    "Alan",
    "Katherine",
    "Edsger",
    "Barbara",
    "Donald",
    "Frances",
    "Tim",
    "Radia",
    "Linus",
    "Margaret",
    "Dennis",
    "Hedy",
    "Ken",
    "Sophie",
    "Niklaus",
    "Anita",
    "Bjarne",
    "Mary",
];
const LAST_NAMES: &[&str] = &[
    "Lovelace",
    "Hopper",
    "Turing",
    "Johnson",
    "Dijkstra",
    "Liskov",
    "Knuth",
    "Allen",
    "Berners",
    "Perlman",
    "Torvalds",
    "Hamilton",
    "Ritchie",
    "Lamarr",
    "Thompson",
    "Wilson",
    "Wirth",
    "Borg",
    "Stroustrup",
    "Keller",
    "Okafor",
    "Nakamura",
    "Silva",
    "Novak",
    "Haddad",
];
const COMPANIES: &[&str] = &[
    "Analytical Engines",
    "Harbour Bakery",
    "Northwind Joinery",
    "Blue Fern Studio",
    "Cobalt Logistics",
    "Meadow Vets",
    "Kestrel Accountants",
    "Juniper Dental",
    "Orbit Bikes",
    "Saltmarsh Surveys",
    "Lantern Books",
    "Granite Builders",
];
const CITIES: &[&str] = &[
    "Leeds", "Bristol", "Glasgow", "Cardiff", "Belfast", "York", "Norwich", "Exeter", "Dundee",
    "Bath",
];
const STAGES: &[&str] = &["lead", "contacted", "proposal", "won", "lost"];
const TAGS: &[&str] = &[
    "vip",
    "referral",
    "newsletter",
    "event",
    "partner",
    "renewal",
];

/// A fixed sequence, so every run fills the same workspace.
struct Sequence(u64);

impl Sequence {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, bound: usize) -> usize {
        (self.next() % bound as u64) as usize
    }

    fn pick<'a>(&mut self, values: &[&'a str]) -> &'a str {
        values[self.below(values.len())]
    }
}

/// The time each sample of one operation took.
#[derive(Default)]
struct Samples(Vec<Duration>);

impl Samples {
    fn time<T>(&mut self, started: Instant, value: T) -> T {
        self.0.push(started.elapsed());
        value
    }

    fn report(&self) -> Value {
        let mut sorted = self.0.clone();
        sorted.sort();
        let at = |quantile: f64| {
            let index = ((sorted.len() as f64 - 1.0) * quantile).round() as usize;
            sorted.get(index).map_or(0.0, |value| millis(*value))
        };
        let total: Duration = sorted.iter().sum();
        json!({
            "count": sorted.len(),
            "p50_ms": at(0.50),
            "p95_ms": at(0.95),
            "p99_ms": at(0.99),
            "max_ms": sorted.last().map_or(0.0, |value| millis(*value)),
            "total_ms": millis(total),
        })
    }
}

fn millis(duration: Duration) -> f64 {
    (duration.as_secs_f64() * 1_000_000.0).round() / 1_000.0
}

/// When each action ran, for the battery estimate: the sampler outside the
/// process records the processor time, wake-ups and writes, and the
/// estimate shares them out by these stretches of time.
struct Marks(Option<std::fs::File>);

impl Marks {
    fn from_env() -> Self {
        Self(
            std::env::var("LIMIARA_FOOTPRINT_MARKS")
                .ok()
                .map(|path| std::fs::File::create(path).expect("marks")),
        )
    }

    fn now() -> u128 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_nanos())
    }

    /// Runs `count` repetitions of an action as one stretch.
    async fn run<T>(
        &mut self,
        action: &str,
        count: usize,
        work: impl std::future::Future<Output = T>,
    ) -> T {
        let begun = Self::now();
        let value = work.await;
        self.record(action, count, begun);
        value
    }

    fn record(&mut self, action: &str, count: usize, begun: u128) {
        let ended = Self::now();
        if let Some(file) = self.0.as_mut() {
            writeln!(file, "{action} {count} {begun} {ended}").expect("mark");
        }
    }
}

struct Device {
    directory: tempfile::TempDir,
    keys: Arc<MemoryKeys>,
    workspace: Uuid,
    owner: LocalOwner,
}

impl Device {
    fn new() -> Self {
        Self {
            // Under TMPDIR: the iOS job points it at a directory the
            // simulator and the Mac share.
            directory: tempfile::tempdir().expect("dir"),
            keys: Arc::new(MemoryKeys::new()),
            workspace: Uuid::now_v7(),
            owner: LocalOwner {
                user_id: Uuid::now_v7(),
                display_name: "Ada Lovelace".into(),
                role_id: Uuid::now_v7(),
            },
        }
    }

    /// Opens the workspace as the app does: an encrypted database in the
    /// workspace's directory, and a standalone host behind the bridge.
    fn open(&self) -> Opened {
        let files = device_databases(self.directory.path(), self.keys.clone());
        let host = DeviceHost::standalone(
            Arc::new(SqliteObjectStore::new(files.clone())),
            self.workspace,
            self.owner.clone(),
            Workspace {
                name: "My notebook".into(),
            },
        );
        Opened {
            files,
            bridge: Bridge::new(host),
            prefix: format!("/api/v1/workspaces/{}", self.workspace),
        }
    }
}

struct Opened {
    files: Arc<SqliteTenantDatabases>,
    bridge: Bridge,
    prefix: String,
}

impl Opened {
    async fn call(&self, method: &str, rest: &str, body: Option<Value>) -> Value {
        let mut request = http::Request::builder()
            .method(method)
            .uri(format!("{}{rest}", self.prefix));
        let bytes = match body {
            Some(body) => {
                request = request.header("content-type", "application/json");
                serde_json::to_vec(&body).expect("body")
            }
            None => Vec::new(),
        };
        let response = self
            .bridge
            .handle(request.body(bytes).expect("request"))
            .await;
        let status = response.status().as_u16();
        let value = if response.body().is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(response.body()).unwrap_or(Value::Null)
        };
        assert!(
            (200..300).contains(&status),
            "{method} {rest}: {status} {value}"
        );
        value
    }
}

/// A record as a person would keep it: a name, contact details, a company,
/// a stage, a value, a date, tags and a paragraph of notes.
fn client(sequence: &mut Sequence, index: usize) -> Value {
    let first = sequence.pick(FIRST_NAMES);
    let last = sequence.pick(LAST_NAMES);
    let company = sequence.pick(COMPANIES);
    let domain: String = company
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect::<String>()
        .to_lowercase();
    let tags: Vec<&str> = (0..sequence.below(3))
        .map(|_| sequence.pick(TAGS))
        .collect();
    json!({
        "name": format!("{first} {last}"),
        "custom:email": format!("{}.{}.{index}@{domain}.example", first.to_lowercase(), last.to_lowercase()),
        "custom:phone": format!("+44 7700 9{:05}", index % 100_000),
        "custom:company": company,
        "custom:city": sequence.pick(CITIES),
        "custom:stage": sequence.pick(STAGES),
        "custom:value": (sequence.below(500) * 100) as f64,
        "custom:last_contacted": format!("2026-{:02}-{:02}", 1 + sequence.below(11), 1 + sequence.below(28)),
        "custom:vip": sequence.below(10) == 0,
        "custom:tags": tags,
        "custom:notes": format!(
            "Met {first} at the {} meetup. Interested in the {} plan; follow up after the \
             quarter closes. Prefers email in the morning, and asked for a quote covering \
             installation, training for two people and a year of support.",
            sequence.pick(CITIES),
            sequence.pick(STAGES),
        ),
    })
}

/// The definitions a person would set up for a simple client list.
async fn define(opened: &Opened) {
    opened
        .call(
            "POST",
            "/objects",
            Some(json!({"name": "client", "label": "Client", "plural_label": "Clients", "searchable": true})),
        )
        .await;
    let stages: Vec<Value> = STAGES
        .iter()
        .map(|stage| json!({"value": stage, "label": stage}))
        .collect();
    let fields = [
        json!({"name": "email", "label": "Email", "field_type": "email", "unique": true, "searchable": true}),
        json!({"name": "phone", "label": "Phone", "field_type": "phone", "searchable": true}),
        json!({"name": "company", "label": "Company", "field_type": "text", "indexed": true, "searchable": true}),
        json!({"name": "city", "label": "City", "field_type": "text", "indexed": true}),
        json!({"name": "stage", "label": "Stage", "field_type": "picklist", "indexed": true, "options": stages}),
        json!({"name": "value", "label": "Value", "field_type": "currency", "scale": 2, "indexed": true}),
        json!({"name": "last_contacted", "label": "Last contacted", "field_type": "date", "indexed": true}),
        json!({"name": "vip", "label": "VIP", "field_type": "boolean"}),
        json!({"name": "tags", "label": "Tags", "field_type": "text_list"}),
        json!({"name": "notes", "label": "Notes", "field_type": "long_text", "max_length": 4000}),
        json!({
            "name": "commission", "label": "Commission", "field_type": "formula",
            "formula": "custom:value * 0.1", "formula_type": "currency", "scale": 2,
        }),
    ];
    for field in fields {
        opened
            .call("POST", &format!("/objects/{OBJECT}/fields"), Some(field))
            .await;
    }
    opened
        .call(
            "POST",
            &format!("/objects/{OBJECT}/validation-rules"),
            Some(json!({
                "name": "no_negative_value", "condition": "custom:value < 0",
                "message": "Value cannot be negative", "error_field": "custom:value",
            })),
        )
        .await;
}

/// What a person does after opening the app, at the current size. Each
/// kind of read runs as its own batch, so the battery estimate can cost it.
async fn reads(
    opened: &Opened,
    ids: &[String],
    sequence: &mut Sequence,
    marks: &mut Marks,
) -> Value {
    let picks: Vec<String> = (0..READS)
        .map(|_| ids[sequence.below(ids.len())].clone())
        .collect();

    let mut by_id = Samples::default();
    marks
        .run("read_one", READS, async {
            for id in &picks {
                let started = Instant::now();
                let record = opened
                    .call("GET", &format!("/objects/{OBJECT}/records/{id}"), None)
                    .await;
                by_id.time(started, ());
                assert_eq!(record["id"], json!(id));
            }
        })
        .await;

    let mut list = Samples::default();
    marks
        .run("list_page_50", READS, async {
            for _ in 0..READS {
                let started = Instant::now();
                let page = opened
                    .call(
                        "GET",
                        &format!("/objects/{OBJECT}/records?sort=name&limit=50"),
                        None,
                    )
                    .await;
                list.time(started, ());
                assert!(!page["data"].as_array().expect("page").is_empty(), "{page}");
            }
        })
        .await;

    let cities: Vec<&str> = (0..READS).map(|_| sequence.pick(CITIES)).collect();
    let mut filtered = Samples::default();
    marks
        .run("filtered_page_50", READS, async {
            for city in &cities {
                let started = Instant::now();
                opened
                    .call(
                        "GET",
                        &format!("/objects/{OBJECT}/records?filter[custom:city]={city}&limit=50"),
                        None,
                    )
                    .await;
                filtered.time(started, ());
            }
        })
        .await;

    let terms: Vec<&str> = (0..READS).map(|_| sequence.pick(LAST_NAMES)).collect();
    let mut search = Samples::default();
    marks
        .run("search", READS, async {
            for term in &terms {
                let started = Instant::now();
                opened.call("GET", &format!("/search?q={term}"), None).await;
                search.time(started, ());
            }
        })
        .await;

    let stages: Vec<&str> = (0..READS).map(|_| sequence.pick(STAGES)).collect();
    let mut query = Samples::default();
    marks
        .run("query_50", READS, async {
            for stage in &stages {
                let statement = format!(
                    "SELECT name, custom:value FROM {OBJECT} WHERE custom:stage = '{stage}' \
                     ORDER BY custom:value DESC LIMIT 50"
                );
                let started = Instant::now();
                opened
                    .call(
                        "GET",
                        &format!(
                            "/query?q={}",
                            url::form_urlencoded::byte_serialize(statement.as_bytes())
                                .collect::<String>()
                        ),
                        None,
                    )
                    .await;
                query.time(started, ());
            }
        })
        .await;

    let mut timeline = Samples::default();
    marks
        .run("history", READS, async {
            for id in &picks {
                let started = Instant::now();
                opened
                    .call(
                        "GET",
                        &format!("/objects/{OBJECT}/records/{id}/history"),
                        None,
                    )
                    .await;
                timeline.time(started, ());
            }
        })
        .await;

    json!({
        "records": ids.len(),
        "read_one": by_id.report(),
        "list_page_50": list.report(),
        "filtered_page_50": filtered.report(),
        "search": search.report(),
        "query_50": query.report(),
        "history": timeline.report(),
    })
}

/// The workspace's files, and what its tables hold.
async fn disk(device: &Device, opened: &Opened) -> Value {
    let mut files = Map::new();
    let mut total = 0u64;
    let directory = device.directory.path();
    visit(directory, directory, &mut files, &mut total);
    let pool = opened.files.pool(device.workspace).await.expect("pool");
    // Page sizes by table and index, where SQLite was built with dbstat.
    let pages: Vec<(String, i64)> = sqlx::query_as(
        "SELECT name, SUM(pgsize) FROM dbstat GROUP BY name ORDER BY SUM(pgsize) DESC",
    )
    .fetch_all(&pool)
    .await
    .unwrap_or_default();
    let tables: Vec<(String,)> =
        sqlx::query_as("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
            .fetch_all(&pool)
            .await
            .expect("tables");
    let mut rows = BTreeMap::new();
    for (table,) in tables {
        let (count,): (i64,) = sqlx::query_as(&format!("SELECT COUNT(*) FROM \"{table}\""))
            .fetch_one(&pool)
            .await
            .expect("count");
        if count > 0 {
            rows.insert(table, count);
        }
    }
    json!({
        "files": files,
        "total_bytes": total,
        "bytes_by_table": pages.into_iter().collect::<BTreeMap<_, _>>(),
        "rows_by_table": rows,
    })
}

fn visit(root: &Path, directory: &Path, files: &mut Map<String, Value>, total: &mut u64) {
    for entry in std::fs::read_dir(directory).expect("directory").flatten() {
        let path = entry.path();
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        if metadata.is_dir() {
            visit(root, &path, files, total);
        } else {
            *total += metadata.len();
            // The workspace id names the files; the report shows their
            // kind only.
            let name = path
                .strip_prefix(root)
                .map(|relative| relative.display().to_string())
                .unwrap_or_default();
            let kind = if name.ends_with("-wal") {
                "write-ahead log"
            } else if name.ends_with("-shm") {
                "shared memory index"
            } else {
                "database"
            };
            let entry = files.entry(kind).or_insert(json!(0));
            *entry = json!(entry.as_u64().unwrap_or(0) + metadata.len());
        }
    }
}

#[tokio::test]
async fn a_local_workspace_on_a_device_costs_what_the_report_says() {
    let size: usize = std::env::var("LIMIARA_FOOTPRINT_RECORDS")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(300);
    if let Ok(path) = std::env::var("LIMIARA_FOOTPRINT_PID") {
        std::fs::write(path, std::process::id().to_string()).expect("pid");
    }
    let mut marks = Marks::from_env();
    if marks.0.is_some() {
        // The sampler polls for the process id: give it time to start
        // before the first action, so that action is sampled too.
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    let idle_seconds: u64 = std::env::var("LIMIARA_FOOTPRINT_IDLE_SECONDS")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(0);
    let mut sequence = Sequence(0x5eed_1a5e_d00d_f00d);
    let device = Device::new();
    let mut phases: Vec<(String, f64)> = Vec::new();
    let mut phase =
        |name: &str, started: Instant| phases.push((name.to_owned(), millis(started.elapsed())));

    // A new workspace: its key, its encrypted database and its tables.
    let started = Instant::now();
    let workspace_begun = Marks::now();
    let opened = device.open();
    opened.call("GET", "/objects", None).await;
    marks.record("create_workspace", 1, workspace_begun);
    let created_ms = millis(started.elapsed());
    phase("create the workspace", started);

    let started = Instant::now();
    marks.run("define", 1, define(&opened)).await;
    phase("define an object with 11 fields and a rule", started);

    // Records one at a time, each in its own transaction, as a person
    // saves them.
    let mut creates = Samples::default();
    let mut ids = Vec::with_capacity(size);
    let mut versions = BTreeMap::new();
    let mut checkpoints = Vec::new();
    let started = Instant::now();
    let mut stretch_begun = Marks::now();
    let mut stretch = 0;
    for index in 0..size {
        let body = client(&mut sequence, index);
        let begun = Instant::now();
        let record = opened
            .call("POST", &format!("/objects/{OBJECT}/records"), Some(body))
            .await;
        creates.time(begun, ());
        let id = record["id"].as_str().expect("id").to_owned();
        versions.insert(id.clone(), record["version"].as_i64().expect("version"));
        ids.push(id);
        stretch += 1;
        if ids.len() == FIRST_CHECKPOINT && size > FIRST_CHECKPOINT {
            marks.record("create", stretch, stretch_begun);
            checkpoints.push(reads(&opened, &ids, &mut sequence, &mut marks).await);
            stretch_begun = Marks::now();
            stretch = 0;
        }
    }
    marks.record("create", stretch, stretch_begun);
    phase(&format!("create {size} records"), started);
    checkpoints.push(reads(&opened, &ids, &mut sequence, &mut marks).await);

    // Changes: edits, then records moved to the recycle bin and back.
    let changes = (size / 10).clamp(10, 500);
    let mut updates = Samples::default();
    let started = Instant::now();
    let edits_begun = Marks::now();
    for _ in 0..changes {
        let id = ids[sequence.below(ids.len())].clone();
        let version = versions[&id];
        let begun = Instant::now();
        let record = opened
            .call(
                "PATCH",
                &format!("/objects/{OBJECT}/records/{id}"),
                Some(json!({
                    "expected_version": version,
                    "custom:stage": sequence.pick(STAGES),
                    "custom:value": (sequence.below(500) * 100) as f64,
                })),
            )
            .await;
        updates.time(begun, ());
        versions.insert(id, record["version"].as_i64().expect("version"));
    }
    marks.record("edit", changes, edits_begun);
    phase(&format!("edit {changes} records"), started);
    let removals = (size / 50).clamp(5, 100);
    let mut deletes = Samples::default();
    let mut undeletes = Samples::default();
    let started = Instant::now();
    let removals_begun = Marks::now();
    for id in ids.iter().take(removals) {
        let version = versions[id];
        let begun = Instant::now();
        opened
            .call(
                "DELETE",
                &format!("/objects/{OBJECT}/records/{id}?expected_version={version}"),
                None,
            )
            .await;
        deletes.time(begun, ());
        let begun = Instant::now();
        opened
            .call(
                "POST",
                &format!(
                    "/objects/{OBJECT}/records/{id}/undelete?expected_version={}",
                    version + 1
                ),
                None,
            )
            .await;
        undeletes.time(begun, ());
    }
    marks.record("delete_and_restore", removals, removals_begun);
    phase(&format!("delete and restore {removals} records"), started);
    let on_disk = disk(&device, &opened).await;

    // The app closed and opened again: the database is reopened and the
    // first screen loads.
    opened.files.close_all().await;
    drop(opened);
    let started = Instant::now();
    let reopen_begun = Marks::now();
    let reopened = device.open();
    reopened.call("GET", "/ui/contributions", None).await;
    reopened
        .call(
            "GET",
            &format!("/objects/{OBJECT}/records?sort=name&limit=50"),
            None,
        )
        .await;
    let reopen_ms = millis(started.elapsed());
    marks.record("reopen", 1, reopen_begun);
    phase("reopen and load the first list", started);

    // The phone locked and unlocked with the workspace open: on lock the
    // app closes the encrypted file, as iOS makes it unreadable, and the
    // first request after unlocking opens it again (ADR 0024, "On the
    // phone").
    let started = Instant::now();
    marks
        .run("lock_and_unlock", LOCKS, async {
            for _ in 0..LOCKS {
                reopened.files.suspend().await;
                reopened.files.resume().await;
                reopened
                    .call(
                        "GET",
                        &format!("/objects/{OBJECT}/records?sort=name&limit=50"),
                        None,
                    )
                    .await;
            }
        })
        .await;
    phase(&format!("lock and unlock {LOCKS} times"), started);

    // The app open on the first list with nothing to do: whatever runs now
    // (timers, pools, the runtime) costs battery for as long as it is open.
    if idle_seconds > 0 {
        let started = Instant::now();
        marks
            .run(
                "idle_second",
                usize::try_from(idle_seconds).unwrap_or(usize::MAX),
                tokio::time::sleep(Duration::from_secs(idle_seconds)),
            )
            .await;
        phase(&format!("stay open for {idle_seconds} s"), started);
    }
    let on_disk_after_close = disk(&device, &reopened).await;
    reopened.files.close_all().await;

    let report = json!({
        "records": size,
        "build": if cfg!(debug_assertions) { "debug" } else { "release" },
        "target": format!("{}-{}", std::env::consts::ARCH, std::env::consts::OS),
        "create_workspace_ms": created_ms,
        "reopen_ms": reopen_ms,
        "idle_seconds": idle_seconds,
        "phases": phases.into_iter().map(|(name, ms)| json!({"name": name, "ms": ms})).collect::<Vec<_>>(),
        "writes": {
            "create": creates.report(),
            "edit": updates.report(),
            "delete": deletes.report(),
            "undelete": undeletes.report(),
        },
        "reads": checkpoints,
        "disk": on_disk,
        "disk_after_close": on_disk_after_close,
    });
    let records_bytes = report["disk_after_close"]["total_bytes"]
        .as_u64()
        .unwrap_or(0);
    assert!(records_bytes > 0, "{report}");
    if let Ok(path) = std::env::var("LIMIARA_FOOTPRINT_REPORT") {
        std::fs::write(path, serde_json::to_vec_pretty(&report).expect("json")).expect("report");
    }
    println!("{}", serde_json::to_string_pretty(&report).expect("json"));
}
