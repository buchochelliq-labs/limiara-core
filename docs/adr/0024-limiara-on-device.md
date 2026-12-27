# 0024: Limiara on the phone

## Status

Accepted as direction (2026-10-12). Builds on ADR 0001 (modular
monolith), ADR 0006 (open core), ADR 0007 (control and data plane),
ADR 0013 (swappable storage), ADR 0015 (object engine), ADR 0016
(sharing), ADR 0018 (change data capture), ADR 0022 (automation) and
ADR 0023 (integration APIs). The work is tracked as an epic with one
issue per slice in §8. Amended 2026-12-04: standalone workspaces
(#300).

## Context

Limiara aims to be an open-core CRM that people can carry: "Salesforce in
your pocket". Salesforce's mobile app is a thin client. It caches some
records, but the platform (objects, formulas, validation, automation,
sharing) lives on the server, and offline work is limited and brittle.

Limiara can do better because of choices it has already made:
- The object engine is a Rust library (`platform-objects`), not a
  server. Metadata, records, formulas, validation rules, automations,
  sharing, history and the change log all run through `ObjectService`
  over a store trait.
- That trait has a SQLite adapter that passes the same conformance suites
  as PostgreSQL, with one database file per workspace (ADR 0013).
- Every change has a version and lands in an ordered change log with
  positions (ADR 0018). Composite and bulk APIs apply changes with
  expected versions (ADR 0023), and API clients and OIDC give machines and
  people a way in without passwords.

So the engine can run on the phone itself, over an embedded SQLite file,
rather than a client imitating it.

## Decision

### 1. The engine runs on the device

The mobile app embeds the same `platform-objects` engine as the server,
compiled for iOS and Android, over the SQLite adapter. Formulas,
validation rules, before-save automations, sharing checks, history and the
change log behave on the phone exactly as on the server, because they are
the same code and pass the same conformance suites. No business rule is
re-implemented in the app.

Domain-neutrality holds: the device carries the kernel engine and
first-party plugins that declare the `sqlite` backend (ADR 0013 §5). It
does not carry plugins that need PostgreSQL.

### 2. Two modes: standalone and synced

- **Standalone.** One person, one or more local workspaces, no server.
  This is a complete personal CRM:
  - objects, fields and records, defined on the phone;
  - formulas, validation, automations, search and history.
  It is part of the community edition and needs no account, network or
  Limiara-hosted service (ADR 0006, ADR 0007).
- **Synced.** The device holds a replica of a server workspace for one
  member. The server stays the authority:
  - for metadata, sharing, after-save automations and every other member's
    changes;
  - the device works offline and syncs when it can.
  Any Limiara server can be the other end, self-hosted or hosted.

A standalone workspace can later be *published* to a server, becoming a
synced one, because both share the same metadata and record model.

### 3. Sync is built from the change log and versions

- **Pull.**
  - The device reads the server's change log for the workspace from its
    last position (ADR 0018) and fetches the records and metadata that
    changed.
  - If the position has expired (beyond the change log's retention), it
    resynchronises with `touched_after` (#120), as integrations do.
- **Metadata has its own feed.** The record change log (ADR 0018) carries
  record changes only; object, field, validation-rule and automation
  changes leave events but no log entries. The server therefore keeps a
  workspace metadata version that every metadata change increments. Each
  pull returns it, and when it moved the device fetches the current
  definitions before applying record changes, so it never validates
  against a stale schema. Offline edits made under the old metadata are
  revalidated by the server on push, as any push is.
- **Push.**
  - Local changes are queued in order with the version each was based on.
  - They are sent as composite requests (ADR 0023 §1), so related changes
    land together and keep their references.
  - The server runs its full save path: validation, sharing, automations,
    evidence. The result, including any automation changes, comes back
    through the next pull.
- **Conflicts.**
  - A version conflict never overwrites silently. The member sees both
    versions, field by field, and chooses.
  - Fields only one side changed merge automatically.
  - Deletes win over edits only with confirmation.
- **Rules on both sides.** Validation rules and before-save automations
  run on the device for immediate feedback and again on the server, which
  decides. A change the server rejects returns to the member with the
  server's message, like a conflict.
- **Server-only work.** After-save automations, background and scheduled
  jobs, workspace events and integrations run on the server in synced
  mode, so they run once. In standalone mode they run on the device, and
  background jobs run while the app is active.

### 4. Only what the member may see reaches the device

- Sync is per member and filtered by the server's sharing (ADR 0016).
  The device receives only records the member can read, and only the
  fields they may read once field-level security exists (#174).
- Losing access needs its own channel, because the change log cannot
  carry it: ADR 0018 leaves sharing changes out of the log, the log omits
  records a member can no longer read, and a removed member cannot pull at
  all. So:
  - each pull also returns a per-device revocation set: the ids of
    replicated records the member can no longer read, computed by the
    server against what the device holds (its replica manifest), and the
    device deletes them;
  - a removed member's or revoked device's next contact, refused by the
    server, returns a wipe instruction rather than a plain `401`, and the
    device deletes the workspace replica;
  - a device that cannot reach the server holds a lease: past a
    workspace-set offline limit it locks the replica until the next
    successful pull, so data does not outlive revocation indefinitely on
    a device that never reconnects.
- Local data is encrypted at rest: SQLite with a key held in the OS
  keychain or keystore.
- An administrator can remotely revoke a device. The device is wiped on
  its next contact, and its tokens are revoked immediately.
- Sign-in uses OIDC authorization code with PKCE through the system
  browser (RFC 8252), as the web does. There are no passwords. The device
  holds a refresh token scoped to the object engine routes, like an API
  client (ADR 0023 §3), not a browser session.

### 5. One interface for web and phone

The React app shell is packaged for iOS and Android with Tauri 2, whose
Rust core links the engine directly:
- the shell talks to a local command bridge that implements the same
  routes and problem codes as the HTTP API;
- the same pages, Object Manager, record pages and search work on the
  phone;
- navigation still comes from the UI contribution endpoint, never
  hard-coded.

The phone layouts are the responsive layouts the UX work already defines
(narrow screens, touch targets, the search bar on small screens), not a
second design. No third-party JavaScript runs in the app's origin.

Built (2026-11-02): the bridge serves the server's own handlers, not a copy
of them.
- The object routes live in `platform-objects-http`, generic over an
  `ObjectsHost`. A host supplies the engine for a verified `Caller`, and
  the member directory that names users, roles and share grantees. The
  workspace API is one host, over PostgreSQL; it inserts the `Caller`
  from its workspace boundary. Its routes, JSON and problem codes did not
  change, and its acceptance suite proves it.
- `platform-device` is the other host, over the replica. `Bridge::handle`
  takes an `http::Request` and answers it in process through the same
  router, so the native shell can hand it requests from a custom URI
  scheme with no port and no network.
- The bridge adds the three routes the shell needs first: `/api/v1/me`,
  `/api/v1/workspaces` (the one synced workspace) and the workspace's
  `ui/contributions`, which carries the engine's navigation and
  permissions. Plugin pages are server-delivered and are absent offline.
- Every request runs as the signed-in member. Another workspace answers
  `404 workspace.not_found`, as the server does for a workspace the caller
  is not a member of. A locked replica answers `409 sync.lease_expired`.
  The change stream answers `404`, because the device follows the server's
  stream with the sync client.
- Only the writes the sync loop takes to the server run on the device:
  record changes (create, update, delete, undelete, owner change), which
  the push queue sends as composite operations. Definitions, validation
  rules, automations, object permissions, sharing, saved reports and bulk
  jobs are made on the server; on the device they would never reach it.
  The bridge answers `403 sync.server_only` for them and leaves the manage
  permissions out of its contributions, so the shell hides those actions.
- Member and role names come from the offline directory (below). Before
  the first sync, only the member's own name is known.
- Still to come: the Tauri project with its URI-scheme handler,
  keychain-backed encrypted storage, the device's sign-in screens, and
  the iOS and Android builds.

Built (2026-11-03): the desktop shell (`apps/device-shell`).
- Tauri 2 serves the web build and the bridge from one `limiara://`
  origin: `/api/...` goes to `Bridge::handle`, and every other path is the
  embedded web build, with `index.html` for the shell's own routes. The
  web shell's relative `/api/v1` requests reach the bridge unchanged, so
  `apps/web` has no device-specific code.
- Every response carries a content security policy that allows only the
  shell's own origin (`default-src 'self'`, no framing, no plugins). No
  script from elsewhere runs in the origin.
- The shell is its own Cargo workspace, because it links the platform's
  GUI libraries (WebKitGTK on Linux), which the server workspace must not
  need.
- Until device sign-in (#204), it opens a demonstration workspace: an
  encrypted replica with sample records, keyed in memory and recreated
  at each launch.
- Verified on Linux under Xvfb: navigation from the bridge's
  contributions, an object list, a record page, and an edit saved through
  a `PATCH` with a request body. The iOS and Android builds (#180, #213)
  reuse the same handler; on those platforms, as on Windows, the start URL
  is `http://limiara.localhost/`.

### 6. Local-only capabilities are plugins

Phone features are first-party plugins with explicit runtime capabilities,
never ambient device access:
- camera and attachments;
- location on a record;
- calling and messaging from phone fields;
- contacts import;
- push notifications.

Each asks the OS permission only when used.

### 7. Edition boundary

The app, standalone mode, sync with any Limiara server and export of a
local workspace are all in this repository. Entitlements, where a hosted
offering uses them, are checked by `EntitlementService` and are never
authorization decisions (ADR 0006).

### 8. Slices

1. **Engine on device:** build `platform-objects` and the SQLite adapter
   for iOS and Android. Run the conformance suites on device simulators in
   CI.
2. **Standalone app:** the Tauri shell with the local command bridge.
   Objects, records, search, formulas, validation and automations on the
   phone. Encrypted storage.
3. **Sync, pull:** per-member replica from the change log, with sharing
   filtering and access-loss deletion.
4. **Sync, push:** a queue of local changes sent as composite requests,
   with conflict resolution.
5. **Device identity:** OIDC with PKCE, device tokens, revocation and wipe.
6. **Phone capabilities:** camera and attachments (with the object-store
   file port, #192), location, calling, notifications.
7. **Publish:** turn a standalone workspace into a synced one.

## Backup to the member's own cloud (2026-10-19)

A standalone workspace exists only on the phone until it is published
(§2), so losing the phone must not lose the workspace. The device keeps a
continuous, encrypted copy in the member's own cloud storage. This is not
sync and has no authority: it holds a copy of one person's data and is
read only to restore it.

**What is not used.**
- The live SQLite file is never kept in a syncing folder such as iCloud
  Drive or OneDrive. Those services copy whole files in their own order,
  so a database and its write-ahead log can be uploaded out of step and
  merged into a "conflicted copy". Either corrupts the workspace.
- Litestream does not run on the phone. It streams SQLite's write-ahead
  log from a separate process to S3-compatible storage, Azure, Google
  Cloud Storage, SFTP or a folder. iOS gives an app no background process,
  iCloud has no S3 or server API, and streaming into an iCloud Drive
  folder on a Mac has the same out-of-order and offloading risks as the
  live file. Litestream is the backup for self-hosted SQLite servers
  instead (ADR 0013, "supported free backends").

**What is used.** The same approach as Litestream, a snapshot plus every
change after it, applied to workspace changes rather than database pages:
1. **Snapshot.** Weekly, and after a large import or a restore, the device
   takes a consistent copy with SQLite's backup API and encrypts it. It
   uploads the copy and keeps the latest two.
2. **Change journal.** Every local write also enters a backup journal in
   the same transaction. The journal is separate from the push queue,
   because the push queue sends only record operations through the
   composite API (ADR 0023) and metadata changes stay out of the record
   change log. The journal holds three kinds of entry:
   - record changes;
   - metadata changes: objects, fields, permissions, validation rules and
     automations, as the definition each change produced;
   - file changes from the file port (ADR 0013): a file added, by content
     hash, or a file removed.
   The device sends each entry, encrypted, to the member's cloud as soon as
   the app is online. When the app is suspended, it catches up the next
   time the OS wakes it.
3. **Files.** Each file is uploaded once as its own encrypted object, named
   by its content hash. A snapshot lists the hashes it needs, so a file is
   deleted from the cloud only when no kept snapshot or later journal
   entry refers to it.
4. **Restore.** A new device downloads the newest snapshot, decrypts it,
   fetches the files it lists, then replays the journal after it in order:
   metadata, records and files, as they happened. A metadata change
   therefore lands before the records that depend on it. Each entry
   carries the version it produced, so an entry that is already applied is
   skipped.

**Where it goes.**
- On Apple devices, the CloudKit private database. Changes are separate
  records, not files, so there is no file merge, and storage counts
  against the member's own iCloud allowance.
- Elsewhere, an app folder in OneDrive (Microsoft Graph), Google Drive or
  Dropbox, holding journal bundles, files and snapshots.
- Each destination is an adapter behind one backup port, the same way files
  sit behind the file port (#192).

**Security.**
- Everything is encrypted on the device before upload. The provider sees
  ciphertext and object sizes, never records.
- The key lives in the keychain or keystore. iCloud Keychain can carry it
  to the member's other Apple devices. Otherwise the member keeps a
  recovery key, shown once when backup is turned on. Without it, a restore
  on a non-Apple device is impossible, which is the point.
- Provider sign-in is OAuth with PKCE. Tokens stay in the keychain and are
  limited to the app's own container or folder, never the whole drive.
- Backup is a first-party plugin with an explicit capability (§6). It is
  off until the member turns it on.

**Synced workspaces.** The server is the record of a synced workspace, so
the device does not back it up. It backs up only standalone workspaces and
any changes still waiting to be pushed.

**Edition.** Backup to the member's own account is part of the app (§7).

**Also possible later.** The same journal, read by the member's
other devices, gives one person standalone sync between their own phone,
tablet and Mac, with no Limiara server. It is one-person only: a shared
workspace still needs a server to enforce sharing and validation.

## Measured footprint (2026-10-13)

The first measurements come from a host build (x86-64 Linux), with no
phone build yet:
- **Engine:** `platform-objects` and the SQLite store, built for size
  (`opt-level = "z"`, LTO, `panic = "abort"`, stripped), come to 3.6 MB
  (1.6 MB gzipped). That build still links the PostgreSQL driver.
- **Web shell:** the bundle is 660 KB, about 150 KB of gzipped JavaScript.
  Tauri uses the system web view, so the whole app should install in the
  low tens of megabytes. That is an estimate until slice 1 measures it.
- **Records:** 10,000 contacts with five fields each fill about 50 MB of
  SQLite, about 5 KB per record:
  - the records table itself is about 6 MB;
  - search terms and indexes are about 20 MB;
  - the evidence tables are about 16 MB: outbox 8 MB, audit log 4.5 MB,
    change log 3.3 MB.
- **Speed:** saving one record, in its own transaction, takes about 3 ms.
  Finding one by an indexed email among 10,000 takes about 14 ms.

This changes the plan in three ways:

1. **Device builds leave out the PostgreSQL driver.** The database driver
   in `platform-objects` becomes a feature, so a device build compiles
   SQLite only.
2. **Evidence tables have retention on the device.**
   - In standalone mode nothing publishes the outbox, so it would grow
     without bound. Device workspaces prune outbox entries and keep audit
     and change-log entries for a set period.
   - In synced mode the server is the record of evidence, so the device
     keeps only what sync has not yet acknowledged.
   - With retention, a record should cost about 2.5 KB before attachments.
3. **Imports and the first sync write in batches.** Writing many records
   in one transaction keeps a 10,000-record import well under the 30
   seconds that one-record transactions would take on server hardware.
   Phone storage is slower still.

Slice 1 measures binary size, memory and timings on real ARM devices
before these numbers go into release notes.

## Continual sync (2026-10-19)

Sync runs continually while it can, not on a timer or a button. The live
change stream (ADR 0018) carries it, and nothing waits for a full pull.

- **Foreground, pull.** While the app is open and online, the device holds
  `GET /objects/changes/stream` open from its last position.
  - Each `change` event names a record. The device fetches that record
    through the record API, which applies sharing, and writes it to the
    replica.
  - A `metadata` event announces the workspace metadata version: before
    the first changes, and whenever definitions move. When it differs from
    the replica's version, the device fetches definitions before it applies
    further changes.
  - Streams end after 15 minutes. The device reconnects with
    `Last-Event-ID`, which also re-checks its session and membership.
  - After an `expired` event, it resynchronises with `touched_after`.
- **Foreground, push.** A local change is queued in the same transaction
  as the write. The queue is flushed as soon as the device is online:
  - straight away after a write, after a short pause so a burst of edits
    goes as one composite request;
  - again after each reconnect.
  The server's result, including any automation changes, comes back through
  the stream, not a second request.
- **Background.** Phones suspend apps, so the server never holds a
  connection to a sleeping device.
  - A change in a workspace sends a content-free push notification, at
    most one every few minutes per device: "workspace changed", with no
    record names or values. It goes through Apple's or Google's service,
    which therefore sees no customer data.
  - The device wakes and runs one short pull and push within the time the
    OS allows.
  - The OS background schedulers (`BGAppRefreshTask`, WorkManager) also
    run a periodic catch-up.
- **Offline.** Edits keep queueing. On reconnect, the push queue flushes
  and then the stream resumes from the stored position. The offline lease
  (§4) still applies.

Built (2026-10-19):
- The stream with resume and expiry (ADR 0018).
- The workspace metadata version: a column on `change_counters`
  (PostgreSQL migration 0032, SQLite step 0017). The engine increments it
  in the same transaction as each object, field, permission, rule or
  automation change. Change pages return it, and the stream announces it.
- Device sign-in and revocation (ADR 0029): OIDC through the system
  browser with the app's own PKCE, one device per member and workspace,
  rotating refresh tokens, and `auth.device_wipe_required` for a revoked
  device or a member who left. Devices register their push token.
- The revocation set (§4): `POST /sync/revocations` takes the records a
  device holds, up to 1,000 ids a request, and returns those the member can
  no longer read. The server reads them as the member through the query
  language, so sharing and object permissions decide, and it keeps no
  per-device manifest. A device sends its replica after each reconnect and
  after a `metadata` event, since permission changes move the version.
- The push notification port and its APNs and FCM adapters (ADR 0030):
  one content-free "workspace changed" message.
- The worker's notification dispatcher (ADR 0030 §3): devices whose
  workspace moved are told at most once per quiet window.
- Record ids assigned by devices (ADR 0031): a replica's engine takes ids
  from a device range the server keeps on create, so offline records push
  with their references intact.
- Server records in a replica (`ObjectService::with_replica`,
  `apply_remote`, SQLite only, as devices are). A record the server sends is
  stored with its version, owner, stamps, values (roll-ups included) and
  recycle bin state, without validation, automation or a change-log entry.
  The replica keeps the server version each record last took:
  - a pull that is not newer changes nothing;
  - a pull over an edit the member has not pushed yet is a conflict, and the edit
    stays;
  - the server's answer to a push replaces the record unless the member
    edited it again meanwhile.
  A lookup whose target is not on the device yet is indexed when the
  target arrives. After-save automations and background and scheduled work
  do not run in a replica, since the server runs them on push. The device's
  change log therefore holds only the member's own edits, which is the
  push queue.
- The push queue and the replica's stored positions
  (`ObjectService::push_queue`, `take_push_answers`, `record_pull`,
  `sync_positions`):
  - the queue walks the device's change log from the last pushed
    position. Each record whose version moved past the server version it
    last took goes once, in the order of its first change, up to 25 in a
    composite request:
    - a record made on the device as `create` with its id (ADR 0031);
    - any other record as `update` of the fields its changes name, or as
      `delete` or `undelete` (added to composite requests for this) when
      only one side has it in the recycle bin. One push reads up to 1,000
      log entries; when they run on past that, an update sends every
      field, which `expected_version` keeps safe.
    - an owner change as `change_owner` (added to composite requests for
      this). Made with other edits, it is held back like a lookup and goes
      next time.
    - Only changes after the log position at which a record last took the
      server's copy count, so a held-back change pushes alone.
  - A lookup to a device-made record that reaches the server later is held
    back and edited in again after the answer, so it pushes next time.
    Records made offline that point at each other therefore all arrive.
  - Each answer is stored with `apply_remote`, keeping an edit the member
    made meanwhile. An answer with the version the replica already took
    (the server found nothing to change) replaces the local record too. A failed operation, such as a version conflict, keeps
    its edit queued and is reported for the member to settle.
  - The pushed position moves past entries whose records have nothing
    left to send. A device-made record discarded before it went is never
    sent.
  - The pulled position and metadata version are stored after a page is
    applied, and never move back.
- Conflict resolution (`ObjectService::merge_remote`, `settle`), for a
  push answered with a version conflict or a pull over edits not yet pushed:
  - the replica remembers the server's value of each field the member
    changes, the first time after it took the server's copy, so a merge is
    three-way. Only those fields of records with edits not yet pushed are kept,
    and taking a server copy forgets them;
  - fields only one side changed merge on their own, and a field both
    changed to the same value needs nothing;
  - a field both changed differently is a `FieldConflict` with the base,
    the device's and the server's values, for the member to choose. `name`
    and `owner` count as fields;
  - a delete against an edit, on either side, stands only once the member
    confirms;
  - `settle` takes the server's copy, then makes the changes the member
    keeps again as ordinary edits, so validation and history apply and
    they push next time against the server's version. A conflict left
    without a choice is `sync.choice_missing`.

- The sync loop (`platform-sync`, `SyncClient::sync_once`), which the
  phone's Rust core links. It reaches the server through a transport: the
  HTTP one calls the workspace API with the device's access token, and the
  app keeps and rotates the refresh token. One sync:
  1. takes the server's definitions on the first sync and whenever a change
     page's metadata version is newer than the one stored, before applying
     that page (`ObjectService::apply_remote_definitions`):
     - objects, fields and validation rules are matched by API name and
       keep the server's key prefixes, so device-assigned ids match;
     - objects and fields the server no longer describes are retired;
     - nothing is logged, and the server's version is stored with the
       pull;
     - the member's access to each object is granted to the replica
       caller's roles, with read access covering every record the replica
       holds, since the server sent only what the member may read;
     - a lookup or roll-up that names an object the member cannot read is
       left out. The object's active rules come with it, since every
       member who can read an object may read them (ADR 0021, "Reading
       rules"), so the device checks the member's edits offline;
     - the object's quick actions come with it too (ADR 0032 §5, #236);
       the replica keeps those whose fields, presets and, for a create
       action, child object and reference field it holds in service, and
       defers the rest to the server, so the phone offers the same actions
       and running one is an ordinary local write;
     - a key prefix or field type that differs from the replica's is
       `sync.definitions_diverged`: the device starts its replica again;
     - an object the member can read only now has its records read in
       full, since a permission change leaves no log entry and the log
       already passed them while they were hidden.
  2. asks for the revocation set after start, after each reconnect and
     after definitions moved, 1,000 ids a request, and forgets the revoked
     records with their index rows, history and the edits not pushed yet, without a
     log entry (`ObjectService::forget_remote`). Only records the server
     sent are asked about, including those of objects the replica retired,
     so losing access to a whole object erases its records.
  3. pushes the queue. After `records.version_conflict` it fetches the
     server's record and merges it: on its own when no field needs a
     choice, so the merged edits push again in the same sync; otherwise
     the record waits for the member's choice (`SyncClient::settle`). A
     request that stores and merges nothing ends the push, so a change the
     server keeps refusing waits for the member rather than looping.
  4. pulls `GET /objects/changes` from the stored position, reading each
     record through the record API. The first sync, and a pull whose
     position expired, read every record again with `status=any` lists,
     under the current definitions, and then follow the log from the head
     read before.
- The foreground and background runs of the loop:
  - `SyncClient::follow` runs while the app is open and online. It syncs
    once, then holds `GET /objects/changes/stream` open from the stored
    position:
    - it stores each change as it arrives and moves the pulled position
      with it;
    - a `metadata` event with a newer version brings the definitions first,
      with the records of objects the member can read only now, and the
      revocation set;
    - the app calls `local_change` after each write, and the loop pushes
      after a short pause, so a burst of edits goes as one request;
    - when the server ends the stream, every 15 minutes, another sync runs.
      That sync re-checks access with the revocation set, and the stream
      resumes. An expired position reads every record again.
    - A step that started (a sync, a push, storing a change) finishes before
      the app's stop signal is honoured, so no report is lost.
  - `SyncClient::wake` is the short run a push notification or the OS
    background scheduler starts. It is one sync with a time budget:
    - once the budget runs out, it stops between steps, or cuts off the
      request in flight;
    - a step that writes to the replica always finishes, since a SQLite
      transaction cut off part-way would hold the database;
    - what it stored stays stored, and the next sync carries on from there.
    - it never interleaves with the foreground loop: each step that talks
      to the server or writes the replica holds one lock, so a wake that
      starts while `follow` is still alive waits for the step in flight
      and the loop waits for the wake (ADR 0030 §4).
- The offline lease (§4). The app passes the token response's
  `offline_limit_seconds` to `ObjectService::set_offline_limit` at each
  sign-in and refresh, and every sync records contact as soon as the server
  first answers (`record_contact`):
  - past the limit without contact, the replica refuses every member read
    and write with `sync.lease_expired`. The check sits where the engine
    works out what the caller may do, so it covers lists, reads, queries,
    search, saves and conflict resolution;
  - syncing does not go through that check, so the next sync that reaches
    the server unlocks the replica, in the foreground or a background wake;
  - the replica writes down the latest device time it has seen, at most
    once a minute and in a transaction of its own, and measures the lease
    against it. Turning the clock back therefore cannot reopen a lease that
    has run out, and a clock more than five minutes behind that time locks
    too. A clock turned back while the app was not running, before the
    replica saw the later time, is caught by trusted elapsed time when the
    app supplies the OS's monotonic clock (below), within the same boot;
  - while the foreground loop holds the stream open, it confirms contact
    with a request of its own every five minutes (`with_renew_every`), so
    a connected device's lease never runs out;
  - without a limit (a standalone workspace) or before the first contact,
    nothing locks. `ObjectService::lease` tells the app when the replica
    locks, so it can warn the member first.

## Offline directory (2026-11-03)

Built: a synced device holds the workspace's member and role names, so
records name the people and roles they mention while offline.

- Each sync reads `GET /users` and `GET /roles`, which every member may
  read in the browser. A device's access token may read these two lists,
  and nothing else outside the object engine and its own device routes.
  An API client's token is still refused them (`403
  auth.client_route_denied`). It replaces the replica's `replica_members` and `replica_roles`
  tables whole, because members and roles change without the metadata
  version moving. Only names are kept: no email addresses, permissions or
  reporting lines.
- `ObjectService::apply_directory` and `directory` work on a replica only.
  PostgreSQL answers `replica.unsupported`.
- The bridge serves `users` and `roles` from the directory, in the server's
  JSON shapes, so the owner and share pickers work offline. It names
  `owner`, `created_by` and the other user fields in record responses, and
  fills role names in the sharing panel. A member someone added since the
  last sync appears after the next one.
- The bridge also serves `users/{id}` (2026-12-09), the user record that
  `owner`, `created_by` and `updated_by` link to, from the same directory.
  It answers what the device holds and leaves out the rest, rather than
  answering it as empty. For a colleague that is the name. For the
  device's own member it is also their email and role names. The
  reporting line and the joining date stay on the server, except that a
  local workspace's one member reports to no one (`"manager": null`). The
  web page shows a field that is left out as "Not available on this
  device". An id that is unknown, malformed or not in the directory is
  the server's `404 resource.unavailable`. A local workspace serves the
  route too.
- A locked replica (an expired lease) answers `409 sync.lease_expired` for
  the directory too.
- Sharing stays a server change (`403 sync.server_only`), as before. The
  directory only names existing shares.
## Trusted elapsed time (2026-11-03)

Built: the offline lease can also count time on the device's monotonic
clock, which the member cannot set.

- `TrustedClock` is an optional port. `now()` returns a `TrustedInstant`:
  an identifier of the current boot, and the time since that boot,
  including sleep. The app supplies it with
  `ObjectService::with_trusted_clock`:
  - iOS: `mach_continuous_time` with the kernel's boot time;
  - Android: `SystemClock.elapsedRealtime` with the boot count.

  The adapters come with the mobile builds (#180, #213). Without a
  clock, the lease behaves exactly as before.
- Each contact stores the clock's reading next to the wall-clock time.
  This needs two `replica_sync` columns, migration
  `0024_replica_trusted_contact`.
- Within the boot of the last contact, the lease runs out by whichever
  clock says more time has passed. Its expiry moves forward to what
  trusted time leaves, so the app's warning stays accurate. A wall clock
  turned back while the app was closed therefore cannot stretch the
  lease.
- After a restart, the two readings cannot be compared, and the
  wall-clock rule above applies alone. A device can still be restarted
  and have its clock turned back before the app runs again. That case
  is the remaining limitation, and the server-side revocation covers it
  the next time the device makes contact.

## Encryption at rest (2026-11-02)

Built: every workspace file on a device is encrypted with SQLCipher.

- `platform-storage` has an `encryption` feature that builds SQLite as
  SQLCipher 4, with OpenSSL compiled in, so no system library is needed
  on iOS or Android. `platform-device` turns it on. A server built alone
  stays on plain SQLite. In a build of the whole workspace the feature is
  shared, but SQLCipher without a key reads and writes plain files, so
  the server behaves the same.
- Each workspace has its own random 256-bit key, which sqlx sends as the
  first pragma on every connection. It is a raw key, so no password-based
  derivation runs. SQLCipher's defaults apply: AES-256 for each page,
  with a message authentication code on each page.
- The key lives behind the `DatabaseKeys` port: get or create a key, and
  destroy it. The storage layer never stores, logs or derives the key;
  `DatabaseKey` is zeroed when dropped and never prints. sqlx's statement
  and slow-statement logs are off on encrypted connections, because sqlx
  runs the key pragma through its executor and would log its text. The app
  shell's keychain implements it (`apps/device-shell/src-tauri/src/keychain.rs`):
  the Keychain on macOS and iOS, the Credential Manager on Windows, the
  kernel keyring on Linux, and on Android the Keystore, through the shell's
  `device-keystore` plugin. On Android an AES-256-GCM key generated inside
  the Android Keystore encrypts each secret, with the entry's name as
  associated data, and only the nonce and ciphertext are written to the
  app's private preferences; a copy of those preferences without the
  device's keystore decrypts to nothing. `MemoryKeys` serves tests and the
  demonstration workspace.
- A wrong or missing key fails as `SqliteStoreError::Key`, which the
  engine reports as `409 storage.key_unavailable`, never as an empty
  workspace.
- `SqliteTenantDatabases::wipe` closes the workspace's pool, deletes the
  file, its write-ahead log and the folder of its sealed files
  ([ADR 0055](0055-photos-and-signatures.md)), and destroys the key, holding the lock
  that opens pools until the key is gone, so a request made during the
  wipe opens a fresh workspace under a new key. The app calls it on
  sign-out and on `auth.device_wipe_required`.
  *(Amended 2026-12-27: a request made during or after a wipe opens
  nothing; "After a wipe" below says why and how.)*
- *(2026-12-27)* The app may be ended at any moment of a sign-out or a
  wipe, also while a sign-out waits for the server. An empty file
  `wiping/<workspace id>.wiping`, made before anything else and removed
  after the stored session is deleted, makes the next launch finish the
  wipe before it opens anything.
  - That launch says that the device was signed out, whether its copy was
    deleted, and that the device should be revoked on the web, since the
    server may not have heard.
  - The mark stays while a file or the session cannot be deleted, so each
    launch tries again.
  - Where the mark cannot be made, as on a full device, the session is
    deleted first instead. No launch can then open the workspace, but
    nothing deletes files the app was ended before deleting, until the
    member signs in to the workspace again.
  - On iOS the marks' directory is available after the first unlock, not
    completely protected: a server may order a wipe while the phone is
    locked, when no file can be made under complete protection. A mark
    holds nothing but the workspace's id in its name.
  - Marks that cannot be read are logged, and the workspace opens. Refusing
    would lock the member out for as long as the fault lasts, with changes
    not sent yet and no way to sign out.
  - A sign-in clears the old replica, and an old mark with the session it
    was for, before it stores the new session.
- **Threat model.** This protects a lost or stolen device and a copy of
  the app's files, such as an unencrypted backup. It does not protect
  against code running inside the unlocked app, which holds the key while
  the replica is open. It does not replace the OS's own file protection;
  the shells keep that on too.

### After a wipe (2026-12-27)

A test that wipes a phone found the workspace's file there again
afterwards. It was empty and had no key: a task stopped by the wipe had
been waiting for a new connection, which SQLx opens on a thread of its own.
Neither the pool's close nor the wipe can wait for that thread, and it was
allowed to make a missing file. A request still holding the workspace's
engine could do more: it opened a whole new, empty workspace under a new
key. Neither brought data back, but nothing of a wiped workspace may
remain. So:

- Only `SqliteTenantDatabases` itself makes a workspace's file. Its
  connections open files that exist, whenever they get to it.
- Once a workspace is wiped, the databases that wiped it answer
  `409 storage.workspace_missing` for it, to whoever still holds them. Only
  `create`, which signing in, a new local workspace and the demonstration
  call, or restoring a backup starts it again.
- An opening that a wipe ran out of time waiting for makes no file when it
  goes on, and its database is closed rather than handed out. A key the
  keystore made for it that late is destroyed, unless the workspace has
  been started again meanwhile: the key is then the new one's.
- The storage layer restores over an empty database file, which an earlier
  opening may have left, and refuses a file that holds anything. What an
  unfinished restore left is therefore cleared by the app before it
  restores again; "Standalone workspaces" says when.

## Standalone workspaces (2026-12-04)

Built in part (#300): the first slice, plugins and backups. The device worker,
local and synced workspaces side by side, and publishing are not built. This section settles how §2's standalone mode is built,
and its first slice. A local workspace here means a workspace that lives
only on the phone, with no server or account. It does not mean a server
run locally that the phone syncs with: that needs no new design, only the
usual sign-in against that server's address.

### Who the member is

A standalone workspace has a device-local owner:

- When the member creates the workspace, the device makes three ids
  (UUIDv7): the workspace, its owner, and one Owner role.
- The engine's caller is that owner, holding the administration
  permissions an owner holds on a server (`objects.manage`,
  `reports.manage` and the rest), so definitions, validation rules and
  formulas are made on the device.
- The owner's display name is what the member types when creating the
  workspace. It is kept in the workspace's offline directory, so owner
  fields and history name it as on a synced device.
- There is no sign-in and no password. Opening the app opens the
  workspace, as the phone's own lock screen allows: anyone who can use the
  unlocked phone can use the workspace, except for the actions below that
  ask for the phone's owner check again.
- The owner's permission set is built only by the standalone
  constructor. No other path gives a caller these permissions on the
  device.
- Publishing (§8 slice 7) will re-attribute the local owner to the account
  the person signs in with on the server, so history and `created_by` keep
  saying who did what. The server never trusts the local id or display
  name: a local owner id never becomes a way to sign in, and never
  matches, merges with or claims an existing server user. The history it
  brings is marked as asserted by the device. How the link is made is left
  to the publish design.

### One host, two modes

`DeviceHost` takes a mode instead of a second host type, because every
route is the same and only the gate differs. The mode is fixed when the
engine and host are built, and cannot change afterwards:

- **Replica** (today): the engine is built `with_replica`, and the bridge
  answers `403 sync.server_only` to every change except record changes.
- **Standalone**: the engine is built without `with_replica`, so it is the
  authority, as a server's engine is: definitions, validation rules,
  formulas and history behave as on the server. It is built
  `with_client_ids` (ADR 0031), so record ids are already the ones a
  published workspace keeps. The bridge's gate is an allow-list of method
  and route pairs, reads included. Any request not on it answers
  `403 local.unavailable` ("not available in a local workspace"),
  including routes added to the server later. A test lists every route
  the bridge serves and checks each against the list, so a new route is
  refused until it is added on purpose.
- The assistant bridge and the local capabilities are not routes, so the
  gate does not cover them. In standalone mode the app opens no
  assistant, and grants no local capability (`device.assistant`,
  `device.route_context`, `device.replica_changes`): native plugins get
  empty handles. A test checks both.
  *(Amended 2026-12-23 by
  [ADR 0054](0054-notifications-the-phone-writes.md) §2: a local
  workspace grants the capabilities that read no record and reach no
  network. `device.arrival` is the first, built with the arrival prompt
  (ADR 0041 §13), and `device.activity` the second, built with the
  activity in progress (#364), and `device.notices` the third, built with
  the reminder; the three named above stay withheld, and
  the test checks them.)*
  *(Amended 2026-12-24 by ADR 0041 §10: `device.map` too. Its holder is
  handed only the pins the shell read as the owner.)*
- `/api/v1/workspaces` reports the workspace's mode, and the UI
  contributions leave out what a local workspace does not serve, so the
  shell hides those actions instead of failing on them. The shell keeps
  discovering navigation from the contributions. Hiding is a convenience:
  the gate is what refuses.

### Storage and keys

- The workspace's file is encrypted with SQLCipher as a synced replica is
  (ADR 0024, "Encryption at rest"), but local workspaces have their own
  directory and their own keychain key names, apart from the synced
  replica's. A server can therefore never open, overwrite or wipe a local
  workspace, even one that answers with the same workspace id. Sign-in
  also refuses a workspace whose id matches a local one.
- Its key is kept in the platform keychain, as a synced replica's is, so
  the file opens again after a restart. The demonstration workspace keeps
  its memory-only key.
- On iOS the files use the complete file protection class, so they cannot
  be read while the phone is locked. The first slice opens them only while
  the app is in the foreground; the worker slice revisits this if it runs
  in the background.
- The list of local workspaces (id, name, owner id, owner name, created)
  is its own keychain entry, separate from the stored session. Sign-out
  and a wipe the server orders never touch it or the local files.
  Nothing is kept on the device outside the encrypted files and the
  keychain.
- Deleting a local workspace is a wipe: it closes its connections,
  deletes its files and destroys its key (#308). The app asks the member
  to confirm, says the data cannot be recovered while backup (below) does
  not exist, and then asks for the phone's own owner check (Face ID, Touch
  ID or the passcode, through the platform's prompt). That check is the
  platform's, not an app password, and export and publish will ask for it
  too.

### First slice

1. **Create, keep, reopen and delete.** The sign-in screen offers
   "Create a local workspace" (a name and the member's display name)
   beside signing in and the demonstration, and lists the local
   workspaces to open. The open workspace's bar offers "Delete this
   workspace", and the list offers it for each workspace too ("On the
   phone" below).
2. **Define objects on the phone:** workspace objects and their fields,
   formula fields and validation rules, through the Object manager the
   web shell already has.
3. **Records:** create, edit, delete and undelete, list views, record
   pages, history and search. Composite requests too, which a guided
   create (ADR 0046) sends to make its records together, all or none.

Everything else answers `local.unavailable` and is hidden, with a "not
available in a local workspace" state where a page would otherwise be
empty:

- automations (quick actions too in the first slice; served since, see the
  note below);
- sharing, object permissions, members and roles (there is one member);
- reports and dashboards, bulk jobs and imports (archiving too in the first
  slice; served since);
- the worker's recycle-bin purge: the app empties the bins itself, once
  the member was told and the date has come (ADR 0055; see
  [Emptying the recycle bins](../api/device.md#emptying-the-recycle-bins));
- plugins, the change stream, the audit log page and the assistant
  bridge;
- backup, sync and publish.

*(Amended 2026-12-25: a standalone workspace behaves as one with a server
wherever its one member has a use for it. Its quick actions are listed and
defined, not only run, records are archived and unarchived, and the draft
settings are its own. Each goes through the same engine and the same checks
as on a server; only a synced replica still leaves archiving to its server.
What stays refused is not offered: record pages have no Sharing section,
Settings no Members or Devices, and the Object Manager no automations,
assistant access or access by role or field.)*

The engine still writes audit evidence and outbox events into the file in
the same transaction as each change, as on a server. Nothing publishes the
events yet, so the outbox and the audit log grow with each change. The
worker slice publishes and prunes the outbox and gives the audit log a
retention period; until then their size is what each change adds, and a
wipe deletes both with the file.

While the app is signed in to a server, local workspaces stay closed:
using both side by side is a later slice.

### Later slices

1. Plugins on the device: the first-party plugins that declare the
   `sqlite` backend (ADR 0013 §5), enabled per workspace on the device,
   with their objects installed from their manifests as the demonstration
   does today, and ADR 0040's capability grants kept in the workspace's
   file.
2. A worker on the device while the app runs: after-save automations,
   background and scheduled jobs, and the outbox.
   Then automations and quick actions are served.
3. Local and synced workspaces side by side, with switching.
4. Backup to the member's own cloud ("Backup to the member's own cloud"
   above). People should not rely on a local workspace for important data
   before this slice: a lost phone loses the workspace.
5. Publish (§8 slice 7).

### Validation

The bridge's allow-list against every route, the mode in `/workspaces`
and the contributions, the absent assistant and capabilities, the separate
directory and keychain names, the refusal of a matching workspace id at
sign-in, and create, reopen and delete are tested in `platform-device` on
Linux. Running
the app on an iPhone or the iOS simulator needs macOS and Xcode; the steps
go into the device shell's README with the first slice, and what could not
be run here is recorded in its PR.

### On the phone (2026-12-04)

The first slice's app, as built (#300 part C):

- **Delete from the workspace's bar.** The open local workspace shows a bar
  that says it lives only on this device, with Close and "Delete this
  workspace…". The sign-in screen's list offers Delete for each workspace
  too, so one whose files are gone can still be removed. Either way the app
  confirms, says there is no backup, and then the shell, natively, asks for
  the owner check before deleting. The web view cannot skip it: the delete
  route itself asks, on every delete, and deletes only on a pass.
- **No owner check, no delete.** Android and desktop do not offer the app an
  owner check yet, and an iPhone without a passcode cannot give one: there
  the app keeps local workspaces and says deleting needs the owner check. It
  never falls back to deleting without one.
- **Complete protection, checked.** At start the shell gives the local
  directory and everything in it the complete protection class and, on a
  phone, reads the class back. If either fails, local workspaces are
  unavailable on that phone rather than kept unprotected, and the shell
  tries again when the phone next unlocks (a launch while locked cannot
  change the class). When the phone locks, the local files are closed
  before they become unreadable, and nothing opens them again until it
  unlocks: a request in between answers `409 storage.workspace_locked`.
- **The app's page in the Settings app** holds preferences only, since
  anyone with the unlocked phone can change them; no secret and no security
  switch belongs there:
  - Server address: the address the sign-in screen suggests. Signing in
    still goes through the organisation's identity provider.
  - Sync on mobile data (on by default): when off, syncing waits for a
    network that is not metered (mobile data or a personal hotspot) and
    the app says so. Until the phone first reports the network, it counts
    as metered. Holding syncing is not going offline: signing in, the
    profile watch (so lost permissions still apply) and, every 15 minutes,
    a token refresh still run, since they are small, so a device revoked
    while it waits is still wiped. In the background, where that loop does
    not run, each wake while syncing is held still refreshes the token
    within the time the platform allows.
  - Sync only while charging (off by default): syncing also waits for the
    phone to charge (or be full), on the same terms as mobile data above.
    Until the phone first reports its power, it counts as on battery.
  - Start in local workspace (off by default): opens the local workspace
    opened last when the app starts with no server session.
  - Remind me to back up (on by default): each time a local
    workspace opens, the app says it lives only on this device until the
    member dismisses the reminder. *(Renamed 2026-12-25 from "Remind me
    there is no backup", as it also covers a last backup that is a week old
    or needs an earlier recovery key.)*
  - Your name: the name the form for a new local workspace starts with.
    A name the form would refuse is not offered. It is the member's own
    name, kept in the app's settings like the server address, not a
    secret.
  - About (version and build) and Diagnostics (how many local workspaces,
    when a synced workspace last synced, and how much storage the
    workspaces take): counts, times and sizes, never names, ids or
    anything from a workspace.
- **Minimum iOS versions.** The app targets iOS 14 (Tauri's default
  `bundle.iOS.minimumSystemVersion`) and the `device-system` plugin's
  package iOS 13. Every API it uses is older: `NWPathMonitor` (iOS 12),
  `LAContext` with `deviceOwnerAuthentication` (iOS 9), the protected-data
  notifications (iOS 4) and Settings bundles, so no availability check is
  needed.

### Plugins in a local workspace (2026-12-06)

Later slice 1, for the first-party plugins the app carries: Sales,
Contacts and Activities, whose manifests are compiled into the app.

- **Like the demonstration.** A new local workspace starts with all three
  enabled, so its leads, opportunities, people, organisations, tasks and
  events are there from the start. The create form lists them, all ticked;
  the member can untick any. `[]` starts an empty workspace.
- **Changed later.** The local bar's Features panel turns each on or off.
  Turning one off suspends its objects and keeps their records; turning it
  on again resumes them.
- **Through the engine's installer.** Enabling installs the plugin's
  objects from its manifest, resumes them and wakes its dormant objects
  (Contacts' people and organisations); disabling suspends them. Optional
  dependencies are enabled first, so Activities' links reach the objects
  that are on. Nothing goes around the object service: permissions,
  history and validation are the same as for the owner's own objects, and
  a plugin's labels and flags stay the plugin's.
- **Upgraded on opening.** Each time a local workspace is opened, its
  enabled plugins are brought up to the manifests this version of the app
  carries, as enabling them again would: a newer app's fields, picklist
  values and objects arrive, and nothing the owner changed is undone.
  Plugins the workspace has not enabled are left alone. A refused upgrade
  is logged, leaves the workspace as it was and still usable, and is tried
  again on the next opening. A field a newer manifest no longer declares
  stays in the workspace, with its values.
- **Only what the app carries.** The shell refuses any other plugin id
  (`local.plugin_unknown`), refuses a change while no local workspace is
  open (`local.not_open`), and a workspace whose plugins could not be set
  up at creation is deleted rather than left half made
  (`local.plugin_refused`).
- **Navigation.** Contacts' objects stay out of the server's navigation
  until its pages move to the engine (ADR 0035 slice 6). On the device,
  where those pages are not served, the contributions list people and
  organisations for the member who can read them.

ADR 0040's capability grants are not needed yet: none of these plugins
runs code on the device, only declares objects.

## Export to Files and backup to a folder (2026-12-06)

Built on iPhone, all four slices; not on Android or desktop, where the app has no
owner check or file sheets. Until a local workspace has a backup, losing the phone loses
the workspace. Two things are built on one encrypted backup file:

- **Manual exports:**
  - a backup the app can restore, on this phone or another;
  - a readable export of the records as spreadsheets.
- **Automatic backups:** encrypted backups written to a folder the
  member chooses.

The folder can be anywhere the Files app reaches: iCloud Drive, OneDrive,
Dropbox, Google Drive, On My iPhone or an external drive. This covers most
of "Backup to the member's own cloud" (slice 4) without an adapter for
each provider. CloudKit and the change journal remain a later refinement.

### The live file stays in the app

The live workspace is never kept in, or opened from, a folder outside the
app's container, even one the member chooses:

- A syncing provider uploads the database and its write-ahead log out of
  step and corrupts it ("What is not used" above).
- "Optimise Storage" can evict the file, so the workspace would not open
  offline.
- A second device opening it makes a conflicted copy.
- A provider's folder does not keep the complete file protection the app
  sets.

A backup avoids all four. It is one finished, self-contained file that
the provider uploads whole.

### The backup file

- The device copies the workspace with SQLCipher's `sqlcipher_export`
  into a new file, encrypted with the workspace's backup key. The copy is
  made in one read transaction, so it is consistent while the workspace
  stays open.
- Inside the encryption, a `backup_manifest` table holds:
  - the format version;
  - the backup key's id;
  - the workspace's entry from the device's list: its id and name, and
    the owner's id, name and role.
- The file name holds only a random backup-set id, the key's id and the
  time it was made. The workspace's name and id are not in it.

### Keys

- A workspace's backup key is made the first time it is backed up,
  manually or automatically. It is derived (HKDF-SHA256) from a recovery
  key of 160 random bits.
- The member sees the recovery key once, as eight groups of four
  characters (Crockford base32), and is told to keep it somewhere other
  than the backups. The device keeps the derived key in the keychain,
  never the recovery key.
- "Make a new recovery key" replaces the backup key for later backups.
  Earlier backups still need the old recovery key.
- **iCloud Keychain** is a switch in the open workspace's Backups, off by
  default. It is not on the app's page in the Settings app, which holds
  no security switch. When it is on, the backup key is stored as a
  keychain item that iCloud Keychain syncs. The member's other Apple devices on the same Apple account can
  then restore without typing the recovery key, found by the key id in
  the file name. Turning it off deletes the synced copy.
- The workspace file's own key never leaves the device, as before.

### Restore

Restore is offered on the sign-in screen. The member picks a backup file,
or the chosen folder, which lists its backups newest first.

1. The device uses the backup key from the keychain if it has one with
   that id. Otherwise it asks for the recovery key.
2. It opens the file read-only and checks the manifest.
3. It copies the file into a new local workspace file under a new
   keychain key.
4. It opens that file, which applies any migrations the backup lacks.

Restore refuses in these cases, and keeps nothing:
- The backup's migration ledger holds a migration this app does not
  know, so a newer app made it.
- A workspace with the same id is already on the phone, local or synced.
  The member deletes that one first.
- The recovery key is wrong, or the file is not a backup. Both get one
  message.

The workspace keeps its id, owner and role, so record ids and history are
unchanged. The restored workspace keeps the backup's key, so its later
backups need the same recovery key.

*(2026-12-27)* **Ended in the middle.** The phone may end the app at any
step of a restore, or while a workspace is created. Before the key is
made, an empty file `<workspace id>.starting` is put beside the databases.
It goes once the workspace is in the list, and before the workspace is
first opened. The next launch clears what a mark names and the list does
not: its key, its file and the mark. A restore of the same backup does so
too, and starts again.

An unlisted workspace without a mark may be what an earlier version was
ended in the middle of restoring, or the only copy of the member's work. A
launch cannot tell and leaves it alone. A restore of the same workspace
looks at it:

- No file, an empty one, or a file without its key holds nothing anyone can
  read. It is cleared, and the restore goes on.
- A file that opens with its key and holds no table, once what was never
  committed is rolled back, is cleared too.
- A file that holds tables is never replaced. The workspace is put back in
  the list, with its name and owner from the backup, and the restore answers
  `local.workspace_found`. The member opens it, or deletes it in the usual
  way and restores the backup then. What each device chooses for itself is
  off in that entry, as in a restored one.
- A file that its key does not open stays, and the restore answers
  `local.files_unreadable`.
- While the keystore does not answer or the phone is locked, nothing is
  known about the file. It stays, and the restore answers
  `local.storage_unavailable`.

### Automatic backups

- **Turning them on:**
  - "Back up to a folder" is in the open local workspace's settings. The
    member picks a folder with the system's folder picker.
  - The device keeps a security-scoped bookmark to the folder, in the
    workspace's entry in the keychain list. Access lasts while the
    bookmark resolves.
  - A bookmark that no longer resolves, or a folder that refuses a write,
    turns automatic backup off for that workspace and says so.
- **When:**
  - when the workspace closes;
  - when the app goes to the background after at least one change since
    the last backup;
  - at most once a day while it stays open and changing.
- **Writing:** each backup is written to the app's temporary directory,
  then copied into the folder under file coordination as
  `<name>.partial`. Once complete, it is renamed to its final name, so a
  provider never uploads a half-written backup.
- **Keeping:** the device keeps the newest five backups of the backup set
  in the folder. It deletes older ones only after a new one is complete,
  and touches no other file there.
- **Feedback:** the workspace's bar shows when the last backup was made,
  or why it failed. "Remind me to back up" stops reminding once
  automatic backups are on.

### Readable export

- One `.zip` file holds:
  - `objects.json`: every object's definition, with its fields, types and
    options;
  - one CSV file per object, holding its records that are not deleted.
    The columns are Id, Name, Owner, Created and Updated, then one column
    per field.
- A cell that starts with `=`, `+`, `-`, `@`, a tab or a carriage return
  is prefixed with `'`, so a spreadsheet does not run it as a formula.
- The export is not encrypted, so it is never automatic. Before it is
  made, the app says that anyone with the file can read the data, and
  that the file cannot be restored.

### Checks and boundaries

- Asking for the phone's own owner check, as deleting does:
  - each manual export asks for it first;
  - turning automatic backups on, changing the folder, making a new
    recovery key and turning on the iCloud Keychain switch each ask too;
  - automatic backups themselves do not ask.
- Manual exports go through the system's export sheet, so the member
  chooses where the file goes. The temporary file is then deleted.
- Exports, restore and the backup settings run through the controller and
  the shell, not the bridge. The bridge's allow-list stays as it is, and
  no web page can start one without the shell.

### Slices

1. Storage and controller:
   - the backup file, export and restore;
   - backup keys and recovery keys;
   - the readable export;
   - tests on Linux.
2. Manual export and restore in the shell and the web app:
   - the export sheet and file picker;
   - the owner check;
   - showing the recovery key once;
   - "Restore from a backup" on the sign-in screen.
3. Automatic backups:
   - the folder picker and bookmark;
   - when backups are made, writing them safely, keeping the newest five;
   - the status in the workspace's bar.
4. The iCloud Keychain switch, and restoring from it.

### Slice 1 as built

- **Storage** (`platform-storage`):
  - `export_copy` makes the backup file empty first, then attaches it.
    A workspace reopened after a restart opens its file without leave
    to create files, and an attached file opens with the same flags.
  - `read_copy_manifest` reads a backup's manifest read-only, so the
    device knows which workspace it holds before it restores anything.
- **Keys and file names** (`platform-device`'s `backup` module):
  - The recovery key is 160 bits, written as Crockford base32. Typing
    it in lower case, with spaces, or with O for 0 and I or L for 1 is
    accepted.
  - HKDF-SHA256 with the salt `workspace-backup.v1` derives the backup
    key (info `key`) and its 16-digit id (info `id`).
  - Backups are named
    `backup-<set>-<key id>-<UTC time to the millisecond>.workspace-backup`,
    so two backups made in the same second do not collide.
- **The shell's keychain** keeps a workspace's backup key under its own
  name, and again under its key id, so a backup restores without its
  recovery key. Only a 16-digit hexadecimal id becomes an entry name,
  never other text from a file name. A replaced key's id entry is
  deleted, so earlier backups then need their recovery key.
- **Deleting a local workspace** forgets its backup key. Its backups can
  still be restored, with the recovery key.
- **Restore** adds the workspace to the list closed, and the member
  opens it. Its later backups continue the same set under the same key.
  The manifest's names are checked as a new workspace's are, because a
  backup is read as untrusted.
- **The readable export** reads as the workspace's owner through the
  engine:
  - every readable object, with only its readable fields;
  - records live and archived, not deleted;
  - `objects.json` and one CSV per object, in a zip with stored
    entries.
  Owners are shown by name when they are the workspace's owner, and by
  id otherwise.
- **Errors** have stable codes:

  | Code | Meaning |
  | --- | --- |
  | `local.not_open` | No local workspace is open. |
  | `local.recovery_key_needed` | The device has no key for the backup. |
  | `local.recovery_key_invalid` | The text is not a recovery key. |
  | `local.backup_unreadable` | A wrong key, or a file that is not a backup. |
  | `local.backup_too_new` | A newer app made the backup. |
  | `local.backup_already_here` | The workspace is already on the device. |
  | `local.workspace_found` | It was on the device but not in the list, and is listed again (2026-12-27). |
  | `local.files_unreadable` | The device has files of it that cannot be opened; they stay (2026-12-27). |

### Slice 2 as built

- **Routes.** The shell answers them under `/api/device/local/`, beside
  the others for local workspaces. The bridge does not, so no workspace
  page can reach them.

  | Route | What it does |
  | --- | --- |
  | `POST backup` | Owner check, then an encrypted backup offered through the export sheet. Refused with `local.recovery_key_first` until the workspace has a backup key. |
  | `POST export` | Owner check, then the readable export offered through the export sheet. |
  | `POST recovery-key` | Owner check, then a new backup key; answers its recovery key. |
  | `POST restore` | The file picker, then a restore. With `{"retry": true, "recovery_key"}`, the backup picked before. |
  | `DELETE restore` | Forgets a backup picked for a restore that waits for its key. |

- **The owner check** names what is asked, then the workspace's name, so
  no name can reword the prompt. Exporting as spreadsheets is confirmed
  in the app first: the app says the file is not encrypted and cannot be
  restored.
- **The export sheet** is `UIActivityViewController`. The shell writes
  each export into a new directory under the app's temporary directory,
  `exports/`, and deletes that directory once the sheet closes, whatever
  it answered. The temporary directory is not in device backups.
  `exports/` has complete file protection, and is emptied when the app
  starts. If it cannot be protected, exports are not offered.
- **The file picker** is `UIDocumentPickerViewController`, which hands
  over a copy in the app's container: `forOpeningContentTypes:asCopy:`
  on iOS 14 and later, `.import` before. The shell restores the copy and
  deletes it. The member's file is only read, which settles slice 1's
  note that the copy was opened read-write. A copy waiting for its
  recovery key is kept in the shell's memory, one at a time. It is
  deleted when the restore succeeds or fails for another reason, when
  another file is picked, or when the member cancels.
- **The recovery key comes first.** A backup is refused with
  `local.recovery_key_first`, before the owner check, until the workspace
  has a backup key, so no backup ever leaves the device before its key
  has been shown. The app then offers "Make the recovery key", which
  answers the key once from `recovery-key`, and exports the backup when
  the member says the key is kept. The page holds the key only in
  memory; while it is on screen nothing else is offered, and from the
  moment it is asked for until the member says it is kept the bar's
  Close, Features, Backups and Delete wait, so the key cannot be lost by
  navigating away. The shell never stores or logs it.
- **Other platforms.** Android and the desktop have no file sheets yet.
  There the list says `can_export: false`, the app offers neither, and
  the routes answer `device.files_unavailable`.
- **New error codes.** `device.files_unavailable` means the device cannot
  show its file sheets, `device.no_backup_picked` means a retry came
  with no backup waiting, and `local.recovery_key_first` means the
  workspace's recovery key must be made before its first backup.

### Slice 3, part 1 as built: the controller

Automatic backups are decided and written in `platform-device`. The
folder picker, the bookmark, the background trigger and the bar's status
follow in the shell and the web app.

- **The folder** is kept in the workspace's entry in the keychain list,
  as `auto_backup`: the platform's bookmark (base64), the folder's name
  for display, when the last backup was completed, and why the last
  attempt failed.
  - It never goes into a backup's manifest.
  - A restored workspace starts without one, whatever its manifest
    says.
  - The bookmark is never printed or shown.
- **Turning backups on** (`choose_backup_folder`) is refused with
  `local.recovery_key_first` until the workspace has a backup key, and
  backs up at once. An automatic backup never makes a key, since its
  recovery key would never be shown.
- **When a backup is due.** A change is whatever the shell reports after
  a write through the bridge, or a plugin turned on or off. A workspace
  also counts as changed when:
  - it was never backed up;
  - its last attempt failed;
  - its entry is marked `pending`. The mark is set when the app shuts
    down with a change not yet backed up, and while a backup is on its
    way to the folder, so a quit or a crash in between leaves it to be
    made again.

  | Trigger | Backs up when |
  | --- | --- |
  | The folder is chosen | always |
  | The workspace closes | it changed |
  | The app goes to the background | it changed |
  | A change while it stays open | it changed, the last backup is a day old, and no attempt failed in the last hour |

- **Writing.**
  - The backup is made in a directory of its own under the app's
    temporary directory, which is deleted afterwards. Whatever a backup
    cut short left there is deleted at the next launch.
  - Only the copy is made while the workspace is held. The folder is
    written afterwards, one backup at a time, and each step may take at
    most two minutes. A slow provider therefore never holds the
    workspace, a lock of the phone or a delete.
  - Closing returns once the copy is made and the workspace is closed.
    The folder is written in a task of its own. At shut-down such a task
    gets ten seconds before it is stopped, and its backup is still
    marked `pending`.
  - The platform's `BackupFolders` copies it into the folder as
    `<name>.partial` and renames it once complete. It answers the
    folder's file names, and a refreshed bookmark when the old one was
    stale.
  - The controller then deletes the set's backups beyond the newest
    five, and partial copies of the set's backups that an earlier write
    left behind. It deletes only names it could have written for that
    set as automatic backups:
    `auto-backup-<set>-<key id>-<time>.workspace-backup`, with or without
    `.partial`. A manual export is named without `auto-`, so one the
    member saves in the same folder is never deleted. Restore reads the
    key id from either name, so an automatic backup restores without its
    recovery key on a device that holds the key. (Part 2 added the
    prefix; the automatic backups named before it are left alone.)
  - The backup just written is always kept, even when the folder holds
    backups named later than it. That happens when the device's clock went
    back, or another device that restored the workspace backs up to the
    same folder. A restored workspace continues the set, so two such
    devices share one set of five.
- **Failures.**

  | Code | Meaning | Backups |
  | --- | --- | --- |
  | `backup.folder_gone` | The folder can no longer be reached. | Turned off |
  | `backup.folder_refused` | The folder refused the write. | Turned off |
  | `backup.no_backup_key` | The workspace has no backup key. | Stay on |
  | `backup.failed` | Anything else, such as a full device or a locked phone. | Stay on, and the next trigger tries again |

  A failure is kept until a backup succeeds or a folder is chosen again.
  It never holds a close.
- **An older app** reads the list and ignores `auto_backup`, but drops it
  the next time it saves the list. Going back to an older app therefore
  turns automatic backups off; the backups already made stay.

### Slice 3, part 2 as built: the shell and the app

- **Routes.** `backup-folder` joins the shell's routes under
  `/api/device/local/`. Like the others, the bridge does not answer it.

  | Route | What it does |
  | --- | --- |
  | `GET backup-folder` | The open workspace's automatic backups: on or off, the folder's name, the last backup and the last failure. |
  | `POST backup-folder` | Owner check, then the system's folder picker. The folder chosen gets a backup at once. Refused with `local.recovery_key_first` until the workspace has a backup key. Answers `chosen` or `cancelled`, with the status. |
  | `DELETE backup-folder` | Turns automatic backups off. The backups already in the folder stay. No owner check: nothing leaves the device. |

  The session status carries the same status as `auto_backup` while a
  local workspace is open, so the bar shows it. The bookmark is never
  answered.
- **The folder picker** is `UIDocumentPickerViewController` for folders:
  `forOpeningContentTypes: [.folder]` on iOS 14 and later, and the
  `public.folder` document type in `.open` mode on iOS 13. While the
  picker's access lasts, the Swift half makes a bookmark with
  `.minimalBookmark`. It answers the bookmark in base64, with the
  folder's name. The Rust half keeps nothing else of the folder.
- **Writing** (`BackupFolder.swift`) runs on a serial queue of its own,
  never on the main thread:
  - It resolves the bookmark and starts the folder's security-scoped
    access, which is stopped when the step ends. A bookmark that no
    longer resolves, or access that is refused, answers `gone`.
  - It copies the backup as `<name>.partial` under a coordinated write
    (`forReplacing`). It then renames it to `<name>` under a coordinated
    move, and lists the folder under a coordinated read
    (`immediatelyAvailableMetadataOnly`).
  - A partial copy is deleted if either step fails. A stale bookmark is
    answered refreshed, and the controller saves it.
  - Deleting is coordinated too (`forDeleting`), one file at a time, and
    a file already gone is not an error.
  - Names are checked as plain file names on both halves.
  - iCloud keeps a file it has not downloaded as `.<name>.icloud`. The
    listing answers it as `<name>`, and a delete removes the placeholder
    too, so backups another device wrote, or that iCloud evicted, still
    count among the five and are deleted in turn.
  - The system's error text, which can name paths, is never passed on.
    Errors become `gone` (no such file), `refused` (no permission, or a
    read-only volume) or `failed` with a fixed message.
  - A missing source file is checked first, so it cannot read as a
    missing folder and turn backups off.
- **One at a time.** A second folder picker is refused while one is
  showing, so a folder picked in the first cannot answer the second. A
  file provider can hold a write past the controller's two minutes. Until
  it returns, the shell fails later writes and deletes at once
  (`backup.failed`, retried at the next trigger) rather than queue them
  behind it.
- **Triggers.**
  - *A change:* after each successful write through the bridge, and
    after plugins are turned on or off, the shell asks for the `Changed`
    trigger in a task of its own. The change's answer does not wait for
    it, and while one is on its way, later changes ask for nothing more.
  - *The background:* when the app goes to the background, the Swift
    half asks iOS for background time
    (`beginBackgroundTask(withName:expirationHandler:)`). It reports a
    `background` event with an id, and the shell runs the `Background`
    trigger on a thread of its own, then gives the time back with that
    id. If iOS takes the time back first, the backup stays marked
    `pending` and is made at the next trigger.
  - *The phone locking meanwhile:* the copy is made while the workspace
    is held, so closing its files for the lock waits until the copy
    ends. On a large workspace, the copy can still be reading when
    complete protection makes the file unreadable. The read then fails
    and the backup is retried, as `backup.failed`; the backup made so far
    is in the temporary directory and deleted, and nothing is written to
    the workspace. Making the copy stop as the phone locks is follow-up
    work.
  - *Closing:* `close_local`, as in part 1.
- **The app.**
  - Backups offers "Back up automatically to a folder…" and, once
    backups are on, shows the folder and the last backup, with "Change
    the folder…" and "Turn automatic backups off".
  - As with an export, the recovery key comes first: it is shown once,
    and the folder picker opens only after the member says the key is
    kept.
  - The bar adds "backed up" and the time to its summary, and says why
    the last backup failed and whether backups stopped.
  - "There is no backup of this workspace" is no longer shown once
    automatic backups are on.
    *(Amended 2026-12-25: nor after a backup saved from the export sheet.
    The workspace's entry in the list keeps when that was, never in a
    backup's own manifest, and a restored workspace takes the time its
    backup was made. After 7 days the reminder comes back and says when the
    last backup was. The question before a delete says it too, and that
    backups stay where they were saved but need their recovery key, since
    deleting forgets the key here. The reminder says "The app knows of no
    backup": a backup exported before the date was kept is not known.)*
  - *(2026-12-25)* **A date ahead of the clock** counts as no backup, where
    it is read and where the next one is kept: one kept while the device's
    clock was wrong would hide every backup after it.
  - *(2026-12-25)* **A new recovery key** leaves the last backup under the
    earlier one. The workspace's entry keeps that fact
    (`last_backup_earlier_key`), and nothing about either key; it is not in
    a backup's manifest. It is kept before the key is replaced, so a key is
    never replaced without it, and cleared by the first backup under the
    current key. An automatic backup is made at once, or as soon as one
    already on its way has ended, since that one is under the earlier key;
    changes made meanwhile still ask for nothing more. Until then the reminder
    shows with words of its own, and the question before a delete says that
    the backup needs the recovery key the member had when it was made.
  - *(2026-12-25)* **Restoring** takes no device's own choice from the
    backup, whatever its manifest says: automatic backups, the arrival
    question, the lock screen and the reminders start off.
  - *(2026-12-25)* After a restore the app says that what each device
    chooses for itself is off (automatic backups, reminders, the question
    on arriving, the lock screen) and where to turn it on. It also names the
    features that have no records of their own, which are in no backup and
    so start off (`features_off` in the answer). It turns nothing
    on by itself.
  - While a local workspace is open, the app reads the status again when
    it comes back to the foreground, and once a minute, since the device
    makes backups on its own.
- **Turning backups off** does not wait for a backup already on its way
  to the folder. That one backup still lands, and older ones are deleted
  as usual. Backups stay off.
- **Other platforms.** Android and the desktop keep `NoBackupFolders`
  and have no folder picker. There, `POST backup-folder` answers
  `device.files_unavailable`.

### Slice 4 as built: iCloud Keychain

- **A switch per workspace.** "Keep the key in iCloud Keychain…" is in
  the open workspace's Backups, next to the recovery key, since each
  workspace has a key of its own.
- **Read from iCloud Keychain itself.** Whether the switch is on is not
  recorded on the device. Each time, the device looks for the workspace's
  current key id in iCloud Keychain. The item is one for every device on
  the account, and another device can add or remove it, so a flag on one
  device would drift from what is there. A workspace restored with its
  recovery key on a device that shares the store shows the switch on if
  its key is already there.
- **The port.** The controller's backup-key store can offer a second
  store, `SharedBackupKeys`, that the member's other devices share. It
  keeps, finds and removes a backup key by its id. A device without one
  answers `local.key_sharing_unavailable`, and the app does not offer the
  switch there.
- **Routes.** `backup-key-sharing` joins the shell's routes under
  `/api/device/local/`. The bridge does not answer it.

  | Route | What it does |
  | --- | --- |
  | `POST backup-key-sharing` | Keeps the open workspace's backup key in iCloud Keychain. It is refused with `local.recovery_key_first` until the workspace has a backup key, and with `local.key_sharing_unavailable` on a device without iCloud Keychain. Both refusals come before the owner check, which comes next. The shell passes the controller the id of the workspace the owner check named. If another was opened while the check showed, the controller refuses with `local.not_open`. |
  | `DELETE backup-key-sharing` | Removes the key from iCloud Keychain. There is no owner check, since nothing leaves the device. |

  Both answer `{"key_sharing": bool}`. While a local workspace is open,
  the session status carries `key_sharing` on a device that has iCloud
  Keychain, and leaves it out elsewhere.
- **The keychain item** (`ICloudKeychain`, iOS only):
  - It is a generic password under the app's keychain service, with the
    account `shared-backup-key-<key id>`, and `kSecAttrSynchronizable`
    set.
  - It holds the 32-byte backup key in hexadecimal and nothing else: no
    workspace name, id or recovery key.
  - Every query sets `kSecAttrSynchronizable` to true, so it never reads,
    writes or deletes one of the device's own entries.
  - The key id is checked as 16 hexadecimal digits before it reaches the
    account name, so no text from a file name gets there.
  - The item takes the default accessibility, readable while the device
    is unlocked, which is the one an item that syncs can have.
  - It uses the app's default access group, so no entitlement is added.
  - It uses `security-framework`, which the keyring crate already brings
    in, since keyring does not make items that sync.
- **Restore.** When the device holds no key for the backup's key id, it
  looks in iCloud Keychain before asking for the recovery key. As with a
  key held on the device, the backup's manifest must name the same key
  id, or the restore is refused.
- **What changes the shared key:**
  - *A new recovery key,* while the key is in iCloud Keychain: the new
    key is put there, then the old one is removed, and only then does the
    new key replace the device's own. If any step fails, the steps before
    it are undone, as far as the keychain allows, and no recovery key is
    shown. So iCloud Keychain does not keep a key the device has
    forgotten, and the device does not use a key iCloud Keychain lacks.
  - *Turning it off* removes the key from iCloud Keychain. It is one item
    for every device on the account, so another device that restored with
    it needs the recovery key from then on, and its switch reads off.
    Turning it off asks for no owner check, as with stopping automatic
    backups, since nothing leaves the device.
  - *Deleting the workspace* removes its key from iCloud Keychain first.
    If that fails, the delete fails and can be tried again, as when its
    files cannot be wiped.
- **What the app cannot tell.** An app cannot see whether iCloud Keychain
  is turned on for the account. When it is off, the item stays on the
  phone and syncs once it is turned on. So the panel says the key is
  "kept in iCloud Keychain", and that other devices restore without the
  recovery key "where iCloud Keychain is turned on", never that they have
  the key. It also tells the member to keep the recovery key regardless.
- **The app.** Backups shows an "iCloud Keychain" group only where the
  device offers it. Before the owner check, it says that anyone who can
  unlock one of the member's Apple devices can then read the backups.
  As with an export, the recovery key comes first, and the key goes to
  iCloud Keychain once the member says the recovery key is kept.
- **Checked here, and not.** The Rust is checked on Linux, and
  type-checked and linted for `aarch64-apple-ios-sim`. Whether items sync
  between two devices can only be tried on devices signed in to iCloud,
  not on CI's simulator.
- **Other platforms.** Android and the desktop offer no shared store.
  Android's Block Store, and the macOS data-protection keychain (which
  needs the app signed with a keychain access group), are follow-ups.

## Tiered storage (2026-12-06)

Proposed, to be built after the backup slices above: #330 is the object
store, and #331, #332 and #333 are the three tiers. A local workspace can
outgrow the phone. Cold data then moves to the member's own cloud
storage, and comes back to the app's private storage when it is needed.
The live database stays in the app's container throughout ("The live file
stays in the app" above). What moves are sealed objects, each written
once and fetched by name.

### What makes a workspace large

- From "Measured footprint" above, a record costs about 2.5 KB once the
  evidence tables are pruned: about 250 MB for 100,000 records, and
  about 2.5 GB for a million.
- The large items are files (photos, PDFs, scans) and evidence that only
  grows: history, the audit log, and the outbox until the worker slice
  prunes it.
- Tiering therefore starts where it saves most and costs least.

### Order

1. **Files and attachments.** A file is immutable and named by its
   content hash (the file port, ADR 0013).
   - Its bytes move to the cloud once it is uploaded.
   - The phone keeps the newest and the most recently opened files, up to
     a budget the member sets, and evicts the rest.
   - Opening an evicted file fetches it, as Photos does with "Optimise
     iPhone Storage".
2. **Cold evidence and deleted records.**
   - History entries, audit entries and deleted records older than a set
     age move to the cloud in sealed batches.
   - Scrolling a record's history past what is kept fetches the next
     batch.
   - Undeleting a deleted record that has moved fetches it first.
3. **Record bodies**, only if measurements on real workspaces call for
   it.
   - A cold record keeps a stub in the database: its id, name, owner,
     version, sharing, and every value an index, filter, sort, unique
     rule, formula, roll-up or report needs.
   - Its other values move to the cloud.
   - Lists, search and reports read stubs only. Opening the record
     fetches the rest before the page shows it, and an edit waits for the
     fetch.

Nothing that a check needs leaves the phone. Validation, uniqueness,
sharing and permissions always read local data, so a missing object can
only make a page wait, never let a write through.

### Where cold data goes

- On Apple devices, the CloudKit private database: one record per
  object, fetched by id, counted against the member's own iCloud
  storage.
- Otherwise, a folder the member chooses in Files, holding one sealed
  file per object, written as automatic backups are written
  (`.partial`, then renamed).
- Both sit behind one object-store port. Backups and tiering use the same
  store, so an object that has moved is already backed up. A backup
  lists the objects it needs instead of copying them again.

### Latency and offline

- Fetching an object takes about 0.1 to 1 second, depending on the
  network.
- The app prefetches what is likely to be opened next:
  - records related to the one open;
  - records opened recently;
  - the member's own records;
  - the objects in the current list view.
- "Keep offline" pins an object, or a whole object type, on the phone.
- Offline, an evicted item shows "not downloaded" with what is known from
  its stub. It is never shown as empty or as deleted.

### Security

- Every object is encrypted on the phone with an AEAD key derived from
  the workspace's backup key before it leaves. The provider sees object
  sizes and counts, never content or names.
- Object names are random. The map from object to record stays in the
  encrypted database.
- A fetched object is checked against its hash and its record's version
  before use. A substituted or stale object is refused.

### When a server fits better

A workspace approaching millions of records, or used by more than one
person, belongs on a Limiara server: its database holds everything and
the phone keeps only what the member may see (§4). Publishing (§8 slice
7) is that step. Tiering is for one person's workspace that has outgrown
the phone, not a replacement for a server.

## Alternatives considered

- **A thin client over the server API**, as Salesforce does. It is simpler,
  but it gives no real offline work and forces business rules to be
  re-implemented or skipped on the phone. The engine is already a library,
  so it doesn't need to be a thin client.
- **A different embedded store or a conflict-free replicated database.**
  Such databases merge automatically, but the platform's rules (validation, uniqueness, sharing,
  automation) need an authority and explicit versions. Last-writer-wins or
  automatic merges would bypass them. Versions with explicit conflict
  resolution keep the server's rules intact.
- **React Native or fully native UIs.** These mean a second interface to
  build and keep in step with the web. Tauri reuses the web shell and links
  the Rust engine with no bridge to another language.
- **A PWA only.** It is easy to ship, but browser storage can be evicted,
  it is weak for encryption keys, and it can't link the Rust engine without
  WebAssembly limits. A PWA can still serve the web on phones.

## Fields that leave and return (2026-12-22)

An amendment to §4 and to the sync loop above, for a field the server
stops describing to the member (deleted, or one they may no longer read)
and one it describes again.

- **Leaving.** The replica retires the field and, in the same transaction,
  removes its values from the object's records, their merge bases, held
  conflicts, queued changes (values and field names), history entries,
  cleared lookups, the ids its lookups waited for, index rows, search
  terms and the form and kept drafts of the object. Formula fields over it leave the same way, since the
  server hides them with it. The values go once, when the field is
  retired; a device that retired fields before this was so removes theirs
  with the next definitions it takes, once. Still held: the retired
  definition; the field's name, without values, in the audit entries and
  events of the member's own edits; and an answer typed for the field in a
  guided create's draft, which does not say which object each step makes,
  so it stays until the draft is restored (the form drops it then, ADR
  0036 §5.5), discarded or expired.
- **The member's unsent edits to it** go with it and are not kept as a
  draft. They are counted, with no field and no value: one for each field
  of a record the member had changed, and one for each draft that held a
  value of it. The count is the `dropped` of the drafts notices (ADR 0036
  §8), and the member next reads ADR 0036 §5.5's sentence, once. A
  conflict held for the member's review that was over that field alone
  is released, so no card is left with nothing to choose; the record's
  other unsent edits merge on their own at the next sync.
- **Returning, or first held.** The replica brings a retired field back
  under its name, with no values, and marks the object's records to be
  read again whenever a field arrives in an object it already held: making
  a field readable moves no record's version. The reading comes after the
  push, so one that is cut off, or that starts again at each short sync,
  never keeps the member's edits on the device. A copy at the server's
  version takes the values it lacks, merged with the member's unsent
  edits; a field counts as lacking only when the copy holds no value of it
  and the member has not changed it (a field they emptied and have not
  sent is theirs). A roll-up's value arrives the same way on a copy with
  no unsent edits. When the reading meets a value the member wrote into
  the returned field before the server's arrived, both stand as a conflict
  for the member; when that edit was pushed first, the server took it as
  any edit made at the version the device held.
- **Whole-record pushes** clear on the server only the fields the member
  changed, so a field whose values have not arrived is left alone.
- **A role gaining or losing a field's permission** moves no definition.
  It reaches the device through the member's access version (below).

## Access that changes without a definition (2026-12-23)

An amendment to §4 and to the sync loop above. A role of the member's that
gains or loses a permission, and a member put in or taken out of a role,
change what the server describes to them, but move no definition and no
record. The workspace metadata version stays where it was. Until now such
a change reached the device's bridge with the profile, about every 15
minutes, and the replica only when something else moved: the values of a
field the member could no longer read stayed in the file, a field they
could read now did not arrive, and the sync loop acted for the whole
session as the member it was opened with.

- **The access version.** `GET /objects/changes` carries `access_version`
  beside `metadata_version`, and the stream's `metadata` event carries
  both and is sent again when either differs. It is the first 128 bits of
  a SHA-256 digest, in hexadecimal, over a fixed label, the workspace id,
  the member id, the member's system permissions in order, and their role
  ids in order without repeats, each list preceded by its length. With the
  metadata version, which every object permission and field setting
  moves, that is everything a description depends on: object access comes
  from the member's roles and the object permissions, field access from
  their permissions and the field's settings. The reporting line and
  record shares are left out, since they decide which records are read,
  never which definitions.
- **What it tells.** Nothing the member's own profile does not: the
  profile route already gives the device the same workspace, member,
  permissions and role ids, so a device could compute the value itself. No
  other member's data enters it, and it is no counter, so it says nothing
  of an administrator's changes to roles the member is not in. It needs no
  secret for that reason, and it is sent only in answers to the member's
  own authenticated requests. The device treats it as opaque.
- **What it costs.** No query and no stored state: the server computes it
  from the caller it already built for the request (the member's roles are
  read for every engine request, and for every poll of a stream), so there
  is no invalidation to miss. A stream keeps the permissions its request
  began with, as it always has, so it announces a change of roles as it
  happens and a change to what a role holds at the next request: the
  device's own contact request while a stream stays open (every five
  minutes), the next sync, or the stream's reconnection.
- **A stream's value is a signal, never the value kept.** After a role
  change that also changed the member's permissions, a stream computes
  the access version from the new roles and the permissions it began
  with: a value no request would be answered with. Were the device to
  keep it, a later change that made it true (the permission taken out of
  the role again) would look like no change, and a field's values would
  stay. So when a stream's value differs from the one kept, the device
  asks with a request of its own (`GET /objects/changes?limit=1`) and
  compares and keeps only that answer. A role change that also changes
  permissions therefore takes the definitions once, not once for the
  stream's value and again for the next request's.
- **The device.** The replica stores the access version its definitions
  were taken under, and the access version of its own caller then
  (SQLite migration 0076). Definitions are taken again when the metadata
  version is newer, when the server's access version differs from the one
  stored, or when the replica's caller is not the one they were taken as.
  Taking them retires and removes the fields and objects the server no
  longer describes, marks the records of an object that gained a field or
  is newly held to be read again, and asks for the revocation set, all as
  above. A sync whose pull took definitions now asks for the revocation
  set before it ends, not at the next sync.
- **The loop acts as the member the server describes.** When the server's
  access version differs, the loop first asks the app who the member is.
  The app rereads the profile and, when the permissions or role ids
  differ, rebuilds the bridge and hands the loop an engine for the member,
  which the loop takes up before it takes the definitions: the object
  access they grant goes to the member's current roles, and pushes are
  filtered by their current permissions. If the profile cannot be read
  while the access version differs, the sync stops there, before it takes
  definitions, pushes or pulls: the app shows the failure as
  `status.sync_error` and retries with its usual backoff (5 seconds
  doubling to 5 minutes), and the member's unsent edits stay queued until
  a sync gets past the profile. The app hands the loop an engine in the same way
  whenever its own profile refresh changes the member's permissions or
  roles, on its timer or when the app returns to the foreground, and the
  loop then syncs at once.
- **A sync in flight when the member changes.** An engine handed over
  while a step runs is taken up when the step ends, never part-way. That
  step finishes as the member it began as, and may push a change the
  member may no longer make. The server judges every push as the member
  they are now and refuses it, so nothing is stored that their current
  permissions forbid. That sync's report names the refused change
  (`records.field_not_writable`). From then on the loop acts as the member
  they are, and leaves the edit out of every push. The next sync takes
  the definitions as that member and hands the edit back to them
  ("Unsent edits the member may no longer make", below): until then it
  stays in the record on the device and in its queue, unsent. The profile
  is reread by one caller at a time, so the answer read last is the one
  applied last.
- **A reread that is dropped part-way.** The loop's request for the
  profile runs under a background wake's deadline and can be dropped at
  any await. Applying a profile therefore hands the loop its engine,
  rebuilds the bridge and keeps the profile for the next comparison
  before its first await; only the save to the vault follows, and a save
  that failed or was dropped is made by the next reread. A profile is
  never kept without the engine and bridge that go with it.
- **The revocation set stays owed until it is answered.** A request for
  it that fails, or runs out of a wake's time, is made again by the next
  sync.
- **How long a lost field's values can stay.** With the app in the
  foreground and connected: until the stream's announcement for a change
  of roles, and at most five minutes (the contact request) for a change
  to what a role holds. With the app closed, in the background or
  offline: until its next background wake or the next time it is opened
  and reaches the server. Nothing bounds that but the offline lease (§4),
  which locks the replica once the device has been out of contact for the
  workspace's limit; a locked replica shows nothing, and its first sync
  after unlocking removes the values before anything else is read.
- **Whole objects.** A member who loses an object this way (their only
  role that reads it) is no longer described it. The replica retires the
  object and the revocation set, asked for in the same sync, erases its
  records with their index rows, history and merge bases. This was built
  for a withdrawn object permission and needed no change. Unsent edits to
  such a record are kept as the member's own draft, as for any record they
  lose (ADR 0036 §10). That draft holds what the member typed beside the
  labels of an object they may no longer read, and so do their form
  drafts of the object: while the replica holds the object as retired,
  the bridge neither lists nor opens them (`GET /drafts`,
  `GET /drafts/{id}`). They are not deleted: they are the member's again
  if the object is, and they expire like any draft. Two things are
  recorded on the roadmap rather than fixed: the text of such a draft
  stays in the file meanwhile; and a record the member made on the device
  and never sent, of an object they then lose, is never named by the
  revocation set (the server never held it), so its values stay in the
  file under the retired object. The engine reads nothing of a retired
  object, so that record is not opened, listed or found by search, but it
  is not erased, and if the object returns it is on the device again and
  is sent only once the member changes it.
- **Compatibility.** A device that does not know the field ignores it and
  syncs as before. A server that sends none leaves the device following
  the metadata version alone; a change to the member's access then reaches
  the loop when the app's profile refresh hands it the engine, and the
  definitions are taken again then.
- **Standalone workspaces** have no server, one member and no sync loop.
  Nothing changes there; a device's own bridge sends no access version.

## Unsent edits the member may no longer make (2026-12-23)

An amendment to §3 ("a change the server rejects returns to the member")
for one rejection the device can see coming: the member edited a field
offline, and before the edit was sent they may no longer change that
field, though they still read it. The field's definition was made
read-only, or a role of theirs lost its write permission. Until now the
push left the edit out and the device went on showing the member's value:
they believed it saved and the office never saw it.

- **When.** As the replica takes the server's definitions, in the same
  transaction, under the definitions and the member's permissions as they
  now are. Both ways of losing the right arrive there: a definition moves
  the metadata version, and a change to the member's access moves their
  access version, after which the loop takes up the member's engine
  before it takes the definitions (above). So the two behave alike.
- **The record shows the server's value.** Each such field goes back to
  the value the server last sent of it (its merge base), and leaves the
  record's unsent changes: its base, what the queued changes wrote of it
  and its name in them. The record's other unsent changes are sent as
  before. A newer value the server holds arrives with the pull as for any
  field the member did not change. A conflict held for the member's
  review that was over that field alone is released, and a record with
  nothing else to send takes the held copy, the server's, at once.
- **What the member typed is theirs.** It is kept as a `kept` draft of the
  record (ADR 0036 §10) with the reason `not_writable`: the field's label
  and type and the value typed, nothing the server sent. Edits handed
  back from one record at different times share one draft, which is kept
  apart from the draft of a record that left, so neither replaces the
  other. A field handed back a second time holds the later value: the
  draft keeps one value a field, the last the member typed.
- **Only what the member wrote themselves.** A value a before-save
  automation set on the device, or a default the device filled in on a
  record it made (the field's default value or a picklist's default
  option, as the server fills it), was never typed. Each unsent change
  records which of its fields an automation set; such a field goes back
  to the server's value like any other, with no draft and no notice. A
  field the member wrote and an automation then overwrote counts as the
  automation's.
- **Told once.** The record is counted in `returned` of the drafts
  notices when it is handed back, never again at a later sync. `returned`
  counts records, not hand-backs: a record handed back again before the
  member has seen the notice is still one record, and one handed back
  again after they acknowledged it is counted again.
- **Where the value finally goes.** The draft expires like any draft, the
  workspace's expiry days after it last changed (ADR 0036 §9), and is
  then counted in `expired`: that is the end of a value the member
  neither discarded nor typed again. A later hand-back on the same record
  changes the draft and so renews its time for every value in it.
- **Roll-ups.** A roll-up the device computed over the member's value is
  computed again on its master as the value goes back.
- **Nothing is sent later.** The edit is no longer queued, so a permission
  that returns, or a field made editable again, sends nothing on the
  member's behalf: a value the office was told nothing of, possibly weeks
  old, would otherwise land over theirs without the member's doing. A
  draft is never a record change (ADR 0036 §1). The member reads what was
  not sent, opens the record, and makes the change again if they may and
  still want it; the server judges that edit as any other.
- **A record made on the device that has not reached the server** has no
  base. A value in such a field, other than the default the device
  filled in, is handed back the same way and the record sends without it, as it already
  did; before, the server's answer replaced the device's copy and the
  value was lost.
- **A field the member may no longer read** is not handled here and
  nothing of it is kept: its values leave with it and the changes are
  counted in `dropped` ("Fields that leave and return"). A value already
  handed back goes the same way if its field later becomes unreadable,
  since the field's removal covers kept drafts; a draft left holding no
  value is removed with it, so nothing goes on announcing it.
- **The server stays the authority.** Nothing here grants or decides
  access: the device only stops holding a change the server would refuse,
  and a device that has not heard yet pushes the edit and is refused
  (`records.field_not_writable`), then hands it back at its next sync.
- **Whole records are not covered.** A member who loses the right to edit
  an object, or a record that is no longer theirs to edit but still theirs
  to read, keeps their unsent edits to it queued: each sync sends them,
  the server refuses them (`auth.permission_denied`), and only the sync's
  report says so. The same holds for any other refusal, such as a
  validation rule added meanwhile. Handing those back needs more than a
  field's value put back (an unsent delete, a record made on the device,
  an owner change), and is recorded on the roadmap.
- **The conflict review** (ADR 0036 slice 2) drops, and names, a change
  the member may no longer make when a conflict is settled. An edit to a
  field they may no longer change is now handed back before a conflict
  over the record is held, so the review has nothing of it to drop and
  what they typed is kept. The review's own check stays, and is tested,
  for a restriction the device holds while the conflict is already held.
- **Also left as it was.** The device's history of the record still lists
  the member's edit, as it does for a change dropped while settling a
  conflict. A form draft (`edit`, `action`) that holds a value for the
  field is the form's, checked when it is restored (ADR 0036 §5).
- **An answer that was lost.** A push the server applied whose answer
  never reached the device leaves the edit queued; if the field becomes
  unwritable before the device learns of it, the edit is handed back and
  reported as not sent although the server holds it. The record shows
  the server's value, which is the member's, once the pull brings the
  server's copy. Recorded on the roadmap.
- **While the record page is open.** The shell has no push of replica
  changes into an open page; the record page reads the drafts again when
  it becomes visible and every minute while it is, as the conflict notice
  does, and reads the record again when a hand-back appears.
- **Storage.** SQLite migration 0077 adds the `returned` count to
  `replica_draft_notices`. The draft's document carries `counted` until
  the notice is acknowledged, and each stored change (`ChangeValues`)
  names the fields an automation set in `automatic`. Nothing changes on
  the server.
- **Standalone workspaces** have no server and send nothing, so nothing is
  ever handed back: a field its owner makes read-only keeps its value.

## Consequences

- The object engine must stay portable: no PostgreSQL-only logic in
  `platform-objects`, a bounded binary size, and every new feature tested
  on the SQLite adapter. The conformance suites already enforce most of
  this.
- Sync makes versions, the change log and composite requests a public
  contract that old app versions depend on, so they must evolve compatibly.
- Field-level security (#174) becomes a prerequisite for synced data that
  includes restricted fields.
- Devices hold customer data. Encryption, revocation and wipe are part of
  the first synced release, not follow-ups.
