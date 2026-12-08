# Limiara Roadmap

This roadmap is the active delivery guide for Limiara maintainers and contributors. It is gate-based rather than date-based: work advances only when the stated behaviour is implemented and the exit criteria are demonstrably met.

## How to read this roadmap

- **Delivered** means the stated repository artifacts exist. It does not imply that every scaffold or contract is wired into a production-ready path.
- **Current** is the gate being completed now.
- **Next** is the next gated outcome, not work to start independently before the Current gate is stable.
- **Later** describes ordered product direction. Later milestones are intentionally less prescriptive until they are promoted.

Design documents, interfaces, SQL test plans, and proof-of-concept routes are identified as such. They do not count as shipped end-to-end behaviour.

This page is the roadmap's index: each bullet links the GitHub issues that track its work, and each issue carries its own dependencies and acceptance criteria. Work done before the move to this repository is cited as "archived issue N"; those issues were closed in the archived repository and were not carried over.

## Roadmap principles

- **Kernel remains domain-neutral.** CRM, field service, workflow, analytics, and AI functionality are plugins rather than privileged kernel modules.
- **Modular monolith first.** New domains begin inside the deployable `api` and `worker` boundary unless measurements justify extraction.
- **Contracts before marketplace scale.** Plugin manifests, events, UI contributions, migrations, entitlements, and service-plugin protocols remain explicitly versioned.
- **Community edition stays self-hostable.** Hosted control-plane features must not become a runtime dependency for the open/community data plane.
- **Security gates drive sequencing.** Tenant isolation, capability denial, auditability, and supply-chain controls are release prerequisites rather than polish.
- **Evidence determines status.** A capability is not complete until its normal path and important failure modes are executable and tested.

## Delivered — Foundation scaffold

**Outcome:** establish the repository structure, architectural boundaries, and contracts needed to build the first secure vertical slice.

### What exists

- A Rust/TypeScript monorepo with `api`, `worker`, `plugin-runner`, and React web application scaffolds.
- Domain-neutral crates for configuration, observability, database access, identifiers, permissions, audit, events, outbox records, entitlements, and plugin contracts.
- Core and Contacts SQL migrations, including tenant-scoped tables, forced RLS policies for Contacts data, indexes, and plugin migration metadata.
- Docker Compose provisions separate migration and application database roles,
  applies lexically ordered core and enabled-plugin migrations through a
  checksum ledger, and prevents the API and worker from starting when
  migrations fail.
- The complete local Compose stack uses bounded health checks, dependency-safe
  startup, supervised runtime processes, and named PostgreSQL, JetStream, and
  Keycloak volumes. Automated clean-start, failed-dependency, and restart tests
  exercise the operator path.
- A pinned local-only Keycloak fixture imports a public authorization-code and
  PKCE client plus member and non-member test identities, with automated
  readiness, discovery, authorization-entry, and credential checks.
- API, worker, and plugin runner consume one validated YAML/override/nested-env
  configuration contract and expose responsibility-aware liveness/readiness.
- Provider-neutral OIDC authorization-code + PKCE login, durable hashed-token
  sessions, workspace membership resolution, RBAC route boundaries, and stable
  non-disclosing denial responses are wired through the API.
- Plugin manifest parsing, compatibility checks, dependency ordering, lifecycle states, native-plugin interfaces, a Wasm capability-denial proof of concept, and an external service-plugin protobuf contract.
- PostgreSQL-backed Contacts repositories, custom-field definitions, CRUD,
  filtering, pagination, and concurrency behaviour, plus responsive
  metadata-driven UI. The people workflows run against the Contacts API;
  organisation workflows remain fixture-driven Gate 2 work.
- ADRs, threat modelling, plugin guidance, operations notes, and initial security, performance, integration, and usability test artifacts.
- Required supply-chain metadata validation for plugins declared as core out-of-box distributions.

### Current boundaries after Gate 1 and early Gate 2

- Contacts persistence, core API behaviour, route/service permission
  enforcement, and atomic domain/audit/outbox writes are delivered for archived issues
  23-29. At-least-once JetStream publication is delivered for archived issue 30, and
  the forced-RLS transactional inbox pattern is delivered for archived issue 31.
  Activation governs API/UI (archived issue 188) and worker consumers and jobs (archived issue 189).
  Contacts contributes the first real ones: an activity-timeline consumer
  (exposed at `GET .../activity`) and an expired-cursor cleanup job.
  `scripts/test-plugin-lifecycle-acceptance.sh` proves the enable → disable →
  re-enable journey across API, OData, UI navigation and deep links, the
  consumer, and the job on the production binaries (archived issue 190). Page and resource
  metadata are delivered from a durable per-workspace snapshot: compiled-in,
  manifest-verified plugin UI plus published customisations
  ([metadata delivery](../architecture/metadata-delivery.md)). The web image serves the shell same-origin with
  the API and supports deep links (`infra/web/default.conf.template`, archived issue 263).
  The acceptance harness runs the binaries without containers and supplies an
  equivalent proxy. A transaction-local plugin
  execution context, enforced by restrictive RLS, separates plugins inside the
  shared runtime role ([ADR 0010](../adr/0010-plugin-execution-context.md)).
- The worker claims bounded outbox batches, publishes stored envelopes to
  tenant-scoped versioned NATS subjects, retries broker failures, and exposes
  aggregate delivery metrics. The Wasm runner does not yet execute a Wasmtime
  component; external service plugins remain protocol-only.
- The React application has a responsive, metadata-driven shell. The people
  directory, person record, and person create/edit/archive workflows read and
  write the Contacts API (issue #4, see the
  [people workflow notes](../product/application-shell.md#contacts-people-workflows));
  organisation and custom-field administration workflows remain issues #7
  and #8. The platform UX direction ([ADR 0011](../adr/0011-platform-ux-direction.md))
  is being delivered in slices: shell vocabulary, rail and feature launcher
  first (delivered); then object home (table list view, sortable headers,
  filter chips and open actions delivered; bulk actions, hover cards and
  saved list views remain), record page (highlights, stage path, tabs and
  activity timeline delivered; inline edit remains) and record form host
  components (for engine objects, create and edit open as a modal with
  Save, Save & New and Cancel, full screen on phones; related lists offer
  New with the parent filled in, and the shell offers a global New menu;
  admin-defined quick actions are delivered on the web, defined in the
  Object Manager and shown on record pages, and sent to device replicas
  with their definitions, #179 and #236);
  then the workspace layout builder with customisation overlays; then
  personal preferences. Follow-ups: the API searches people by full name (plus exact
  email) only, not by organisation or role; it cannot yet filter people by
  a custom field value; and listing custom-field definitions requires
  `contacts.settings.manage`, so callers holding only
  `contacts.people.custom-fields.read` see no custom fields in the web
  workflows until a read-only definitions listing exists.
- Reproducible lockfiles and Rust/web validation in CI are delivered. Contacts
  application-role RLS and tenant-isolation acceptance, integration,
  performance, and complete Playwright coverage remain archived issue 36, #11, #6 and #56;
  the integration tests (#10) are delivered.

## Delivered — Gate 1: Reproducible platform baseline

**Outcome:** a fresh checkout boots into a durable, authenticated platform kernel that is safe to use for the Contacts implementation.

### Delivery work

- Commit Rust and pnpm lockfiles, pin frontend dependencies, and make formatting, linting, type checking, unit tests, and builds deterministic in CI. **Delivered.**
- Persist plugin discovery, validation, migration, enablement, disablement, and failure state; keep lifecycle changes auditable and safe across service restarts. **Delivered.**
- Reserve the platform plugin namespace and verify required provenance metadata plus the digest of the artifact actually loaded for core plugins. Signature transparency, automated SBOM policy, and marketplace-grade verification remain later work. **Delivered.**
- Add executable integration fixtures and operator documentation for first boot, migrations, identity setup, failure recovery, and health diagnosis. **Delivered.**

### Exit criteria

- From a fresh checkout, the documented Compose command builds the stack, applies migrations with the migration role, reaches healthy readiness, and supports login through the local OIDC fixture.
- Runtime queries use a non-owner application role that cannot bypass RLS; migration ownership and application access are verified automatically.
- Unauthenticated, non-member, and permission-denied requests fail consistently without leaking workspace or plugin state.
- Plugin lifecycle state and audit records survive API/worker restarts, and failed migrations or validation leave the previous usable state intact.
- A core plugin with a non-reserved identity, missing provenance, or mismatched loaded-artifact digest is rejected before enablement and produces an audit record.
- Rust and web validation run from committed lockfiles and pass in CI without documented skips.

## Current — Gate 2: Secure, durable Contacts vertical slice

**Outcome:** prove the platform contracts end to end with a usable Contacts plugin backed by PostgreSQL.

### Product and platform work

- Implement database-backed people, organisations, and tenant-defined custom fields through the Contacts plugin service rather than API-local storage. **Delivered for archived issues 23-24.**
- Complete create, read, update, archive, list, filtering, deterministic cursor pagination, and optimistic-concurrency behaviour with stable problem responses. **Delivered for archived issues 25-27.**
- Enforce Contacts permissions and membership-derived workspace scope at route and service boundaries, with RLS as the database backstop. **Delivered for archived issue 28.**
- Write contact changes, audit records, and versioned outbox events in one database transaction. **Delivered for archived issue 29.**
- Claim and publish the transactional outbox through NATS JetStream with acknowledged at-least-once delivery, bounded retries, and aggregate observability. **Delivered for archived issue 30.** Deduplicate native consumer effects through the tenant-scoped inbox marker in the same transaction, with typed ACK/retry/terminate outcomes. **Delivered for archived issue 31.** Subscription lifecycle wiring and full broker integration evidence are delivered (#5, #10).
- Make persistent plugin enablement drive API availability, navigation, subscriptions, and jobs while disablement retains data and records the lifecycle change. **Delivered for archived issues 188-190** ([ADR 0009](../adr/0009-plugin-worker-contributions.md)); lifecycle audit rows carry the request's correlation id, and refused lifecycle requests are audited.
- Replace the demonstration web screen with plugin-contributed people and
  organisation workflows for list/search/pagination, create, view/edit,
  archive, validation, and permission-denied states. The interaction benchmark,
  visual foundations, responsive shell, and responsive metadata behaviour are
  delivered for archived issues 95-97 and 102. **People workflows are API-backed for
  issue #4**: live search, sort, cursor paging, create, edit with version
  conflicts, and archive, with the browser lifecycle journey exercising
  create → reload → edit → archive against the production build. Organisation
  workflows, custom-field administration, and the complete acceptance gate
  remain issues #7, #8, #6, #58, #45, #64 and #56; the people list
  (#54) is delivered.
- Convert the security, integration, performance, and usability plans into repeatable automated suites, including application-role RLS tests and Playwright accessibility coverage.

### Exit criteria

- Workspace A cannot read, mutate, enumerate, or infer Workspace B Contacts data, including with known internal or public identifiers and pagination probes.
- Contact operations persist across restarts, enforce version conflicts, and atomically produce the expected audit record and versioned outbox event.
- Duplicate delivery is idempotent, failed publication is retryable, and successful publication is observable without claiming exactly-once delivery.
- Disabling Contacts removes its contributed navigation, blocks its routes and background work, retains its data, and writes an audit record; re-enabling restores access safely.
- The web workflows are driven by enabled plugin contributions, pass their accessibility checks, and cover both successful and denied/error paths.
- Unit, integration, tenant-isolation, frontend, and end-to-end suites pass in CI from the reproducible baseline established in Gate 1.

## Next — Limiara in your pocket

**Outcome:** the same engine runs on the phone over an embedded SQLite database, as a standalone personal CRM or as a synced replica of a server workspace ([ADR 0024](../adr/0024-limiara-on-device.md)).

- The object engine and SQLite adapter built for iOS and Android, with the conformance suites run on simulators. For iOS this is wired up: the `ios` workflow (`scripts/test-device-ios.sh`, macOS runner) builds the device crates for iPhone and the simulator, runs the SQLite conformance suite and the `platform-device` tests inside an iOS Simulator, and packages, installs and launches the shell as a simulator app, recording its size and cold launch. Android is wired up too: the `android` workflow (`scripts/test-device-android.sh`, Ubuntu runner) builds the device crates for arm64-v8a and x86_64, runs the same suites on an x86_64 emulator, and installs and launches the shell as a debug APK, recording its size and cold launch.
- A device build without the PostgreSQL driver, retention for the outbox, audit log and change log on the device, and batched writes for imports and the first sync ([ADR 0024](../adr/0024-limiara-on-device.md), "Measured footprint").
- A standalone app: the React shell packaged with Tauri 2 over a local command bridge, with encrypted storage. The bridge is built: the server's object routes now live in `platform-objects-http` and `platform-device` answers them in process over the replica, with the shell's `/me`, `/workspaces` and UI contributions ([ADR 0024](../adr/0024-limiara-on-device.md) §5). The replica is encrypted with SQLCipher under a per-workspace key from a keystore port, and a wipe destroys the key with the files (ADR 0024, "Encryption at rest"). The desktop shell is built too (`apps/device-shell`): Tauri 2 serving the web build and the bridge from one `limiara://` origin, with a demonstration workspace. Its sign-in is built too: the member enters the workspace address from Settings → Devices, signs in through the system browser on a loopback redirect, and the replica opens after the first sync, with its session and keys in the platform keychain and wipe on sign-out or refused refresh ([ADR 0029](../adr/0029-device-sign-in.md) §7). The iOS and Android builds package the shell too. On Android the session and keys are kept through the Android Keystore (the shell's `device-keystore` plugin). Still to come: a Secret Service keychain on Linux that survives logging out. Phones sign in through `ASWebAuthenticationSession` on iOS and a Custom Tab on Android, redirecting to the app's private-use scheme `app.limiara.shell:/callback` ([ADR 0029](../adr/0029-device-sign-in.md) §8).
- Continual sync pull over the live change stream, which already announces the workspace metadata version ([ADR 0024](../adr/0024-limiara-on-device.md), "Continual sync"), filtered by the member’s sharing, with the revocation set that tells a device which records to delete when access is lost (`POST /sync/revocations`, built), and content-free push notifications that wake a suspended device (the APNs and FCM adapters and the worker's dispatcher are built, [ADR 0030](../adr/0030-push-notifications.md)). The app's controller registers the platform's push token with the server and runs the budgeted wake sync, which never interleaves with the foreground loop (ADR 0030 §4); on iOS the shell's `device-push` plugin registers for APNs and runs the wake for each content-free push, tested with a simulated push in the `ios` workflow (ADR 0030 §5). Release iOS builds are signed for App Store distribution with the production `aps-environment` entitlement and uploaded to TestFlight by the `testflight` workflow ([iOS builds for TestFlight](../operations/testflight.md)); its first run with the Apple account's secrets is still to come. Still to come too: Android's FCM half, which needs a deployment's Firebase project, and setting TestFlight's "What to Test" notes from the workflow, which needs App Store Connect API calls once the build has been processed.
- Sync push of queued local changes as composite requests, with field-by-field conflict resolution, and the sync loop that drives push, pull, definitions and the revocation set over the workspace API (`platform-sync`, built). The foreground loop over `GET /objects/changes/stream` and the time-boxed background run a push notification starts are built too. Members read the active validation rules of objects they can read, so a device checks them offline.
- Device sign-in with OIDC and PKCE through the system browser, rotating device tokens, revocation, and wipe on refused contact are built ([ADR 0029](../adr/0029-device-sign-in.md)); the offline lease that locks the replica past the workspace's limit is built too; the device list in the web app's settings (Settings → Devices, with revoke) is built too; an end-to-end check signs people in through the Keycloak fixture on a loopback redirect and syncs with the tokens (`scripts/test-device-sign-in.sh`).
- Phone capabilities as plugins (camera and attachments, location, calling, notifications), and publishing a standalone workspace to a server.
- The owner check on Android and desktop: deleting a local workspace asks for the platform's own owner check (ADR 0024, "On the phone"), which the iOS shell has through `LAContext`. Android (`BiometricPrompt` with device credential) and desktop (Windows Hello, Touch ID or the login password on macOS, `polkit` on Linux) do not offer it to the app yet, so they refuse the delete and keep the workspace. Android also still needs its own file protection and lock handling for local workspaces, and its own settings screen in place of iOS's Settings bundle.
- Battery use on iOS ([Battery use on iOS](../operations/battery.md)). Built: an estimate of each local-workspace action's battery use in every `ios` workflow run, from its processor time, wake-ups and writes in the simulator and a power model not yet calibrated, with a busy-day budget and an idle budget that warn without failing the job. Built too: MetricKit signposts around each sync step, local workspace action, lock and unlock, and bridge request, named from a fixed list with no data in them, and the daily MetricKit reports kept on the phone for 30 days and answered at `GET /api/device/energy`, shown per day and per action on the app's **Battery use** page, which exports them all, with iOS's payloads, through the export sheet. Still to come: a per-device opt-in, off by default, that sends those reports with no record data to the workspace's server for administrators (the server half is built: `PUT`/`DELETE /devices/current/energy`, `GET /devices/energy` with `devices.energy.read`, 90 days kept; the switch, the sending and the administrators' page are not); sync and the radio in the simulator estimate; Android's equivalent (`BatteryManager` and Perfetto traces); and calibrating the model against Power Profiler readings, after which the budgets can fail the job. Also for the app shell as a whole: its routes that change something (`POST` and `DELETE` under `/api/device/`, the battery export among them) check no `Origin` or `Sec-Fetch-Site` header, and the webview does not refuse navigation away from the app's own scheme; only the app's own scripts run there today, but refusing a request from any other origin would keep a page that somehow loads there from popping the export sheet.
- Closing workspace files completely ([#308](https://github.com/buchochelliq-labs/limiara-core/issues/308)): sqlx 0.8's `Pool::close` can return with a connection still open, so `SqliteTenantDatabases` closes a pool until it counts no connection, in `wipe` and in `close_all`, waiting at most two seconds for connections still in use; a wipe then deletes the files and destroys the key all the same, and destroys the key even when a file cannot be deleted. A connection still in use past the limit can, when it finally closes, delete the `-wal` of a workspace created again at the same path, so callers must not hold connections across a wipe. The crash at exit itself was OpenSSL's: SQLCipher's first use initialised it with a handler that frees its state when the process exits, while connections dropped without `close_all` were still closing on other threads (a double free in about one run in thirty of a test that drops encrypted pools under load). `SqliteTenantDatabases::new` now initialises OpenSSL first, without that handler, and the tests close what they open. Remaining: upgrade to sqlx 0.9, whose `close` does this in one call, and drop the workaround; and call `close_all` when the device shell exits, which the desktop shell has no hook for yet.
- An assistant bridge for system assistants on the phone (Siri's App Intents on iOS, AppFunctions on Android 16 and later), as proposed in [ADR 0034](../adr/0034-assistant-bridge.md) (#232, with the assistant policy of #234 and the replica change feed and current-route context of #235; quick actions on device replicas, #236, come first). One domain-neutral Rust interface in `platform-device` runs a small set of operations as the signed-in member through the local command bridge, with two-step writes the member confirms, the `assistant` change source and opt-in OS indexing. Four slices: the policy metadata with the server's re-check on push; the change feed and route context; the bridge operations with conformance tests; and a reference harness that drives the bridge without a phone. The native Swift and Kotlin assistant plugins are built against it separately. Slice 1 is delivered (#234): the assistant policy (workspace switch; per object exposed, writable, indexable with excluded fields, and offered quick actions), all off by default, in both stores with forced RLS, the `/objects/assistant-policy` and `/objects/{object}/assistant-policy` routes, the Object Manager's Assistant access sections, versioned, audited and published, moving the metadata version and carried in replica definitions; and the server's re-check of pushed writes that carry the assistant marker (`403 assistant.not_allowed`). Slice 1's follow-ups, the device's own setting and the marker on the device's push, came with slice 3. Slice 2 is delivered: the replica change feed in `platform-device` (ids only, a bounded buffer with `rebuild` for subscribers that fall behind or start, and events from the member's writes, sync's pulls, push answers, settled conflicts, revocations and definitions, the lease, sign-out and wipe), the current-route context the web shell sends only to a host whose contributions ask for it, the `device.replica_changes` and `device.route_context` local capabilities, and a debug-build route probe plugin checked on the desktop and in the `ios` and `android` workflows ([device plugins](../plugins/device-plugins.md)). Still to come in this area: a server signal that tells a device a plugin was suspended rather than its object made unreadable, which the feed now infers from the object's owning plugin. Slice 3 is delivered: the `assistant.v1` interface in `platform_device::assistant`, reached only by a native plugin holding the `device.assistant` local capability, whose operations (`describe`, `search`, `get`, `list` with at most 5 typed conditions, `timeline`, `actions`, `on_screen`, and `create`, `update` and `run_action` prepared as dry runs and made only by `commit` with a single-use, two-minute token bound to the change, the record version and the metadata version) run as the member through the command bridge after the replica's assistant policy; writes recorded as the assistant's and marked on the device's push (SQLite migration 0035) so the server re-checks them; stable `assistant.*` codes with fixed sentences; the member's per-device setting (assistant access on by default, indexing off until turned on); and the index stream with the launch-time sweep ([device plugins](../plugins/device-plugins.md)). The product owner confirmed the per-device default (assistant access on, indexing off), the push marker covering a record's whole unsent change, and confirmations that list only the fields the request sets (ADR 0034 Status). Slice 4 is delivered: the reference harness `apps/assistant-harness`, which runs JSON scripts (`tests/assistant-harness/`) through `call_json` against a real local server and a synced SQLite replica on an injectable clock, checks every request and answer against the `assistant.v1` contract file (`crates/platform-device/contract/assistant.v1.schema.json`), fails a run that misses an operation, code or index update the contract lists, exports transcripts for native plugins' own tests and runs in CI. Follow-ups: timeline sources on device replicas, so `describe` and `timeline` report them there; and the shell's settings page for the member's per-device assistant settings.
- Languages in the first version ([ADR 0042](../adr/0042-languages.md), proposed): the app follows the phone's language, with an in-app choice of "System language" or a shipped language, per device; English and Portuguese ship first: European Portuguese (`pt-PT`) is the first variant, for the first customer, in Portugal, and Brazilian Portuguese (`pt-BR`) stays designed for as a separate catalogue falling back to `pt`, shipping once it is translated and reviewed. Four slices come before the field service slices that add strings: the shell's message catalogues (FormatJS, ICU MessageFormat, bundled and checked in CI, with a pseudo-locale); plugin and workspace label translations resolved by the engine and carried in the replica; native iOS strings through String Catalogs, with the assistant bridge's sentences per language; and API error messages rendered from their codes. The translation workbench, a member preference that follows the member, locale-aware sorting and search of record values, and further languages remain #186. Slice 1a, the web shell's foundation, is built: FormatJS (`react-intl`) with catalogues in `apps/web/src/locales/` (`en.json` the source, `pt.json` in European Portuguese, `pt-PT.json` for its overrides, empty for now), compiled to syntax trees at build time by `@formatjs/cli` and loaded from a fixed map of language chunks, with typed message ids; resolution from the member's choice, the browser's languages, the workspace default and English along CLDR's parents; Settings → Language, applying at once and kept per browser; `lang` and `dir` on the document; the `en-XA` and `ar-XB` pseudo-locales only when the build asks for development (the development server and the tests), with a check after every build that it offers neither and only reviewed languages; the catalogue checks (same ids as English, ICU that parses with the same arguments, NFC text without Cc, Cf, Co or Cn characters, no repeated keys, a length cap against the source and a script allowlist per language), run by `pnpm test` and before every build, and the bare-string check in `pnpm test`; string arguments isolated with U+2068 and U+2069 in every message; a Portuguese glossary (`apps/web/src/locales/glossary/pt.json`); critical messages and each catalogue's reviews in `apps/web/src/locales/catalogues.json`, a reviewer bound to a hash of every message with its English source along the fallback chain, and a CODEOWNERS reviewer (`.github/CODEOWNERS`) bound to a hash of the critical list and messages; and formats from the resolved language and the browser's region instead of the fixed `en-GB`. The measured cost: the main bundle grows by 56 kB minified (14 kB gzipped), the English catalogue included, and the Portuguese chunk is 30 kB (6 kB gzipped). Remaining for slice 1:
  - Portuguese is reviewed by an independent agent, then a native speaker; until its review record names an accepted reviewer at the current content hash and a CODEOWNERS reviewer, with the back-translation checked, at the current critical hash, release builds offer English only. `pnpm --filter web i18n:hashes` prints both hashes.
  - Strings not yet in the catalogues, outside the bare-string check's scope (`apps/web/i18n/bare-strings.ts`): the object pages, Object Manager, record forms, quick actions, reports, automations, sharing, history and query console (`apps/web/src/objects/`); Contacts (`apps/web/src/contacts/`); the metadata renderer and extension fields (`apps/web/src/plugin-ui/`); user records (`apps/web/src/users/`); the Drafts page, draft prompts and autosave status (`apps/web/src/drafts/`, except Settings → Record drafts); the device's backups and battery pages (`apps/web/src/device/LocalBackups.tsx`, `BatteryReports.tsx`); and the external host, which keeps its own English and French copy. Each joins the check when converted. Navigation and feature labels come from contributions and are translated as metadata in slice 2.
  - Device errors from their codes: the device reports its sync error as English text with no code, so the first-sync warning says only that the app keeps trying; sign-in refusals and local workspace codes without a message still show the device's own text. Each needs a code and a catalogue message (slice 4).
  - The workspace's default language: no server field carries it yet, so the web shell passes none to its resolution; it needs the setting, the `workspace.settings.manage` permission and its audit.
  - The device: the native language list over the bridge, Settings → Language's note linking to iOS Settings, and `Accept-Language` from the shell with `Content-Language` from the server.
  - Playwright journeys in English, Portuguese and `en-XA` at 390 points wide that fail on clipped text, and mirroring directional icons in right-to-left layouts.
- Encrypted backup of standalone workspaces to the member's own cloud: weekly snapshots plus a journal of record, metadata and file changes, streamed as they happen, to the CloudKit private database on Apple devices and to OneDrive, Google Drive or Dropbox elsewhere. Files are uploaded once by content hash. It has a recovery key and replays the journal on restore ([ADR 0024](../adr/0024-limiara-on-device.md), "Backup to the member's own cloud"). The same journal can later sync one person's own devices without a server.
- Litestream backups for self-hosted SQLite servers to S3-compatible storage (R2, B2, SeaweedFS, Garage), with a restore drill in the operations guide ([ADR 0013](../adr/0013-swappable-storage-backends.md)).

## Next — Field service, the first application

**Outcome:** a field service business runs its requests, jobs, schedule and technicians' days on Limiara, on the web and on the phone, offline included. Field service is the first full application on the engine, because there is a real customer for it: where its slices and the Sales slices of [ADR 0037](../adr/0037-sales-pipeline.md) compete, field service goes first ([ADR 0041](../adr/0041-field-service.md), proposed).

- Domain-neutral engine pieces that Sales uses too: an `address` field type with structured parts and optional coordinates, with Open in Maps and Directions handed to the member's chosen maps app; a calendar view for any object with a date or date-time field, with an agenda on phones and rescheduling under field-level security; and a Today home built from cards plugins declare in the `dashboard-card` slot ([ADR 0011](../adr/0011-platform-ux-direction.md)).
- Apps: switchable, presentational sets of navigation with their own home, declared by plugins (Sales; Service and Visits), customised through a workspace layer that survives upgrades or built from scratch in an app builder, with a default per role, per member and per device; apps never grant access (#365).
- The manifest-only Field Service plugin: requests, jobs, visits and checklist items, with lookups to Contacts' people and organisations once ADR 0035's migration lands; signature and photos once the file field (#198) exists.
- My day on the phone: today's visits in order, the next visit with Navigate, On my way (the phone's own Messages app, prefilled; no SMS provider) and Start, kept on the device and queued offline.
- Maps: a web map view through a provider the workspace administrator configures, rendered by bundled first-party code with tiles proxied by the server by default, and no map when none is configured; a native MapKit map on iOS through a plugin with the `device.map` local capability.
- A first-run setup wizard (kind of business, features, CSV import with preview #210, invitations, a first job) and a sample-data workspace.
- Later: a Live Activity, a next-visit widget and App Intents through the assistant bridge on iOS; a dispatch board, route optimisation and geofenced time tracking, with live location only on each member's explicit opt-in. Invoices and payments need their own ADR. A customer-facing portal is out of scope for the open core.

## Later — CRM application

**Outcome:** assemble a coherent CRM from plugins after the secure Contacts slice is proven.

- Leads, opportunities, pipelines and stages, as designed in [ADR 0037](../adr/0037-sales-pipeline.md): a path and a board view for every engine object, then the manifest-only Sales plugin, plugin-declared reports, Contacts on the engine (ADR 0035) and record conversions, in that order. iOS and desktop come first; Android follows. Notes, reminders, and further cross-plugin timeline contributions follow. Field service ([ADR 0041](../adr/0041-field-service.md)) takes priority where the two compete.
- Import/export jobs with preview, validation, duplicate-detection hooks, progress, cancellation, and audit history.
- Reporting read models for pipeline, activity, conversion, and owner performance without raw cross-plugin table access.
- Signed webhooks with replay protection and delivery logs, plus hardened cursor/filter conventions and typed API clients.
- Governed, read-only OData projections for reporting and low-code integrations, including allowlisted filtering, selection, ordering, pagination, permission checks, and RLS. The existing OData endpoints are architectural prototypes, not a Current or Next gate commitment.

## Later — Trameia automation, integrations, and plugin trust

**Outcome:** add governed automation and a connector/plugin ecosystem without granting ambient authority.

- Automation beyond the record-triggered automations of [ADR 0022](../adr/0022-record-triggered-automation.md) (archived issue 298): compensation; approval gates; replay diagnostics; loops over related records; and actions that call connectors.
- Integration APIs beyond the composite requests, bulk jobs and API clients of [ADR 0023](../adr/0023-integration-apis.md): API client scopes narrower than the run-as member, per-client rate limits, an administrator page for API clients, naming the client in record evidence, composite requests that span other routes, bulk inserts or updates matched by external ID, CSV bulk input, and an administrator page for bulk jobs.
- Connector configuration using mediated secret references and capability-scoped outbound access.
- Full artifact signature and provenance verification, transparency identity policy, SBOM generation/scanning, capability-diff review, staged upgrades, rollback, and incident diagnostics.
- Marketplace discovery, compatibility, review, deprecation, and reserved-namespace governance.
- Stronger Wasm execution and external-service isolation, including resource limits, workload identity, mTLS, and network policy.
- Swappable storage backends, as proposed in [ADR 0013](../adr/0013-swappable-storage-backends.md) and tracked in issue #115: PostgreSQL stays the reference backend; SQLite serves single-node installations with one database file per workspace; DuckDB serves analytics. The Contacts store runs on both transactional backends today; kernel stores, the SQLite migration runner, DuckDB analytics and CI conformance runs follow.
- Change data capture beyond [ADR 0018](../adr/0018-change-data-capture.md) (#200, #120): the `touched_after` contract on plugin record APIs (Contacts), purged-record tombstones in the change log for change-data-capture clients (change pages carry only a `purges` count, ADR 0035 G2, since a purged record can no longer be checked for visibility), and workspace-defined platform events published by automation.
- The query language beyond [ADR 0019](../adr/0019-record-query-language.md) (#178): child subqueries, `HAVING`, date functions in `GROUP BY`, traversal into users (`owner.name`), sorting and grouping through relationships, workspace time zones for relative dates, a `POST` form for long queries, and query cost limits on SQLite.
- Relationships beyond the master-detail fields of [ADR 0025](../adr/0025-master-detail-relationships.md) and the roll-up summary fields of [ADR 0026](../adr/0026-rollup-summary-fields.md) (#169): roll-up filter criteria, averages and roll-ups over lookups, background recalculation for very large masters, a junction lock order that cannot deadlock with a cascade, multi-level master-detail, moving details between masters as an opt-in field setting, and converting a lookup into a master-detail field on an object that already has records.
- Related lists and lookup filters beyond [ADR 0028](../adr/0028-related-lists-and-lookup-filters.md) (#169): filters that compare the target with the record being edited, optional filters that only warn, choosing a related list's columns and order, and related lists through junction objects.
- Reports beyond the saved reports of [ADR 0027](../adr/0027-saved-reports.md) (#185, #147): a report builder that writes the query from chosen fields, groupings and filters, matrix reports, folders with sharing, scheduled email subscriptions, CSV and XLSX export, heavy aggregates on the analytics store (#183), and dashboards of report components with running user and refresh.
- Quick actions ([ADR 0032](../adr/0032-quick-actions.md), #179) are delivered: the metadata, API, cascades, Object Manager editor and web record-page buttons, and, with #236, device replicas (ADR 0032 §5): their changes move the workspace metadata version and a device keeps the actions it can run offline, deferring the rest; "Log a call" is delivered with the Activities plugin (ADR 0033 slice 3).
- Activities, as decided in [ADR 0033](../adr/0033-activities.md) (#179), in four slices. Slice 1 is delivered: the domain-neutral `related_to` field type in both stores, the API, related lists, query filters, quick actions and device replicas, and in the web app the Object Manager's allowlist, set when the field is created and changed later from the fields table, and the record form's picker (an object chooser, then that object's candidates). Follow-ups: lookup filters on related-to fields, one per allowed object (ADR 0033 §1), which are refused with `objects.lookup_filter_not_supported` for now; formulas, roll-ups and query traversal through related-to fields. Slice 2 is delivered: plugin-declared engine objects (`[[objects]]` in the manifest, [Declaring objects](../plugins/objects.md)), installed and upgraded through the engine when a workspace enables the plugin, suspended while it is disabled or removed, with `objects.plugin_owned` guarding what the plugin owns, in both stores and over HTTP. Slice 2 follow-ups:
  - purging a removed plugin's objects and records after the plugin retention window (ADR 0012 §6); today they stay suspended, with their records, for export and reinstalling;
  - retiring fields a new plugin version no longer declares: they are kept with their values for now, and a later version may declare an explicit retirement;
  - letting administrators relabel plugin objects and fields per workspace (today only a new plugin version changes labels; administrators may change only the sharing model and hierarchy grant);
  - formula, master-detail and roll-up summary fields in manifests, and validation rules and automations shipped by plugins (plugins ship create quick actions through related actions, slice 3);
  - an export route for a removed plugin's records while its objects are suspended;
  - the Object Manager showing plugin-owned fields as read-only instead of offering edits the API refuses.

  Slice 3 is delivered: the first-party, manifest-only `platform.activities` plugin (`plugins/activities`, [Activities](../product/activities.md)) with Task and Event, discovered by default in development, Compose and the objects acceptance journey; administrators choose the targets of a plugin's related-to fields (`PATCH ... reference_objects`, 0 to 10 objects for a plugin's field, upgrades never overwrite them); and related actions (`[[objects.related_actions]]`), which give every object entering a related-to allowlist a create quick action, here Log a call, once per entry, in both stores and over HTTP. Slice 3 follow-ups:
  - validation rules shipped by plugins, so Activities can check that an event ends after it starts (workspaces can add that rule themselves today);
  - Contacts' Person joining *Who*'s allowlist once Contacts moves onto the object engine; until then administrators point *Who* at person-like workspace objects;
  - a default date for a logged call (formula presets such as "today" are out of scope in ADR 0032).

  Slice 4 is delivered, so ADR 0033 is complete: the Activity timeline. Plugin objects declare timeline sources (`[objects.timeline]`: through fields, a date, and when a record is open), stored per workspace in `timeline_sources` in both stores; `GET .../records/{id}/timeline` merges them as the viewer into an open group and a cursor-paged past group, and names the record's create quick actions that make timeline records; the web record page shows an Activity section with them. Slice 4 follow-ups:
  - the tabs layout of ADR 0011 §3 (Activity, Related, Details) on the record page; today the Activity section sits after Related;
  - completing a task, or rescheduling it, from the timeline;
  - emails as activities (sending, logging and threading), once an email plugin exists;
  - timeline entries on devices: the phone app and device replicas do not show the timeline yet (ADR 0024);
  - a "today" default for a logged call's date, so logged calls sort by their date rather than their creation.
- Plugin capability grants, as decided in [ADR 0040](../adr/0040-plugin-capability-grants.md) (in progress: each workspace's installation keeps the capabilities it granted, events a workspace has not granted are held in PostgreSQL and released once it grants them, and administrators grant declared event types with a reason through `.../plugins/{plugin}/capabilities`; a plugin administration page for pending capabilities, enforcing the other capabilities against the grants, two administrators for a grant (ADR 0039), withdrawing a grant, a gauge of held deliveries and a retention limit for them remain).
- Personal data protection, as proposed in [ADR 0038](../adr/0038-personal-data-protection.md): a field's classification decides the access its values need (`data.personal.read`, `data.sensitive.read`), members without it see masked values and may reveal them one record at a time with a reason, every reveal audited, and `sensitive` or `encrypted` values are encrypted at rest with per-workspace envelope keys. Four slices: enforcement and masking; reveal; encryption at rest; search terms per field, exports and the device and assistant rules.
- Contacts on the object engine, as proposed in [ADR 0035](../adr/0035-contacts-on-the-object-engine.md): People and Organisations become the plugin-declared engine objects `platform.contacts:person` and `platform.contacts:organisation` (prefixes `per` and `org`), with existing data copied per workspace by a verified, restartable and reversible migration on both stores, the v1 Contacts API and `platform.contacts.*.v1` events kept as a deprecated layer over the engine, and the generic engine pages as the UI. Slices:
  1. engine gaps: record archiving (G1, delivered: archive and unarchive, list and query filters, events, history and replica state; archiving offline on a synced device, as a pushed composite operation, and archive triggers for automations remain), recycle-bin purge (G2, delivered: a 15-day per-workspace purge in the worker with batch audit, one `record-purged` event per record, and revocation of purged records on synced devices; the window is an engine constant, and a per-workspace or per-object retention setting, a purge on single-node SQLite servers once they run the worker, and an administrator's "purge now" or "empty the bin" action remain), restoring cleared lookups on undelete (G3, delivered: server-side restore with a system source and counts on the undelete response; restoring on a synced device's own offline undelete before it is pushed remains), a kernel-only migrator that preserves ids, stamps, versions and history, field read and write permissions, fields one plugin adds to another plugin's object (ADR 0012 extensions), a free-form text list type for tags, 320-character emails, field governance metadata (classification, purpose, retention, encryption), a per-object `customise` permission, dormant plugin objects, a name composed from first and last name fields, and optional plugin dependencies for starting allowlist values;
  2. Contacts declares its objects, dormant and empty, alongside the typed store (delivered: both objects with their fields, `per` and `org` prefixes and resource mapping, so extension fields join them; navigation comes with slice 6);
  3. the migration tool with dry run, catch-up, checksums and a 30-day rollback (in progress: the dry run and the first, restartable copy of records with their standard fields, tags, lookups, history, custom fields (disabled and archived ones as read-only fields) and other plugins' values, the catch-up passes and verification, and the administrator route (`.../contacts/migration`), the `api contacts-migration` command and abandoning a copy before cutover, and re-applying custom field definitions Contacts changes after the copy, are delivered in `plugins/contacts/migration` and the API; a field keeps the type and scale it was copied with, so values that outgrow them are refused for the administrator to fix; rollback after cutover comes with slice 5);
  4. the v1 REST routes and events over the engine (in progress: the person and organisation reads, lists, the OData projection and the writes are served by the engine for workspaces in the `engine` phase; the engine keeps one versioned activity entry per write on every object (ADR 0017, "Record activity"); fields keep plugin settings for what a v1 definition says that the engine's field does not, and the v1 definitions, read by the record routes and the list and get definition routes, are the engine's `custom:` fields; v1 responses carry `Deprecation` and `Sunset` for workspaces on the engine; `/activity` is served from it; the engine's record events are translated into the v1 person and organisation events; the custom-field definition writes change the engine field and its rules together, under the engine's rules alone, and their definition events are published from the engine's field events);
  5. the per-workspace cutover (in progress: writes to the old store answer `503 contacts.migrating` with `Retry-After`, and its recycle-bin purge pauses, while a workspace is frozen or on the engine, and the purge of removed plugins' values waits out a freeze; the cutover step is delivered: off unless `platform.migrations.cutover_enabled` is set and refused for a workspace without Contacts enabled, it freezes writes, waits for the activity timeline on PostgreSQL, runs a final pass until nothing changes and the verification, gives roles the §4 object permissions, keeps the custom fields' read permissions, wakes the objects and switches the phase, letting writes resume on any failure before verification (a rollback also releases a freeze left before verification), and announcing engine changes as v1 events from the saved cutover time; the activity timeline now records deletions and restores on PostgreSQL; customisers, such as roles holding `contacts.settings.manage`, may name only fields they read in automations, validation rules, lookup filters and formula fields; rollback after cutover is delivered, within 30 days, copying the engine's changes back with the losses refused until accepted; the Activities entries of §7 join as the objects come into service and the cutover report lists them; the acceptance journey runs the v1 API on a workspace before cutover, after it and after a rollback (`scripts/test-contacts-migration-acceptance.sh`); a shell message for `contacts.migrating` in place of the generic "temporarily unavailable" one remains);
  6. the generic pages, keeping the Contacts pages for workspaces with published page customisations until engine record layouts exist, and Activities naming Person and Organisation through an optional dependency on Contacts (in progress: Activities' optional dependency is delivered with slice 5, and a workspace on the engine without published Contacts page patches or saved Contacts field layouts opens People and Organisations on the generic pages, with saved Contacts links sent to the same record; listing those customisations in the dry run, and removing the Contacts pages once no workspace needs them, remain);
  7. retiring the typed tables, the store port and its adapters; the v1 routes and events are removed no earlier than six months after slice 4 and not before the 0.3 contract.
  Field read and write permissions (gap G5) are delivered: a field names an optional `read_permission` and `write_permission`, set by administrators on workspace fields and declared by plugins on their manifest fields, in both stores, carried to replicas and enforced for every read and write as the member on the server and on devices ([Field permissions](../api/objects.md#field-permissions)). G5 follow-ups: role-based field-level security (#174), granting read or edit per field per role through the same `FieldSecurity::field` check, with field-level access screens; and letting members who hold a field's read permission search it, which needs search terms kept per field. The Contacts cutover now maps the `contacts.*.custom-fields.read` permissions onto the read permission of the `custom:` fields (ADR 0035 §4).
  Separately, the PostgreSQL activity table's check (Contacts migration 0004) refuses the `deleted` and `undeleted` entries the timeline worker writes, and needs a fix on the current store.
- Record drafts ([ADR 0036](../adr/0036-record-drafts.md)): record edit, new-record and quick-action forms autosave the member's input as a draft that is not a record change (no history, events, sync or audit until Save, which takes the normal path). Slice 1 is delivered: web drafts in IndexedDB, encrypted with a per-browser key the server holds (`GET /api/v1/me/draft-key`) and deletes on sign-out, autosave with the restore prompt, Cancel choices, the Drafts list, the leave-page guard and expiry notices, the re-checks of §5, the workspace expiry setting (`GET|PUT /objects/draft-settings`, 7 days by default within 1 to 90, Settings → Record drafts), and the web shell's own Sign out. Remaining:
  1. the conflict review (slice 2): today an edit draft whose record changed restores only when no field conflicts, and one with conflicts can only be kept or discarded;
  2. device drafts in the replica (slice 3): the `replica_drafts` tenant step, the bridge's draft routes and its `drafts` contribution, the expiry reaching replicas with the definitions (the setting moves the metadata version already, but replica definitions do not carry it yet), sweeps after sync, and the push-queue, change-feed and backup exclusions;
  3. server-synced drafts (slice 4), which need their own review (§12);
  4. deleting a deactivated user's draft keys once the platform can deactivate users (`platform_db::delete_user_draft_keys` is ready; deleting a user deletes their keys), and moving the setting under a workspace settings permission if one is added;
  5. field read and write permissions in the restore checks once describe carries them (ADR 0035 G5, #246): the `fieldAccess` hook in `apps/web/src/drafts/model.ts` already honours a field's `access`;
  6. files in drafts, once the engine has a file field (#192): a draft keeps no file content and the form says files must be added again.
- Object areas and administration ([ADR 0039](../adr/0039-object-areas-and-administration.md), proposed): access granted on named sets of objects (areas), including an automatic area per plugin; `objects.manage` split into schema, security and data-governance duties; administration delegated per area under no-escalation rules; a second administrator's approval to lower protection; time-limited elevation with break-glass; and plugin role templates. Later, and never granting access: solutions (versioned, reviewed metadata changes moved between environments) and tags for organising objects.
- Formulas beyond [ADR 0021](../adr/0021-formulas-and-validation-rules.md) (archived issue 298): filtering on formulas that follow lookups or use the time, which needs values kept current from related changes and a schedule.
- Global search beyond [ADR 0020](../adr/0020-global-search.md) (#143): boosting recently viewed records (with the recently viewed service, #148), synonyms and typo tolerance, server-side highlighting, the search bar on narrow screens, plugin objects with typed stores (Contacts) in the index, and a pluggable external search engine fed from the change log.
- Field history beyond [ADR 0017](../adr/0017-field-history.md) (archived issue 311): per-workspace retention limits, export and archival of history to object storage, and hiding entries by role-based field-level security (#174); entries for fields a member lacks the read permission of are already hidden (G5 of ADR 0035).
- Change sources beyond the first slice ([ADR 0017](../adr/0017-field-history.md), "Change source", #233): a `quick_action` source the server checks against the object's actions when the web or a device runs one, carrying other device-side sources through sync push, sources in the change log (ADR 0018) and in the Contacts plugin's own evidence, and naming devices and clients (rather than "via device") in the History panel for members who can see them.
- Standard record fields beyond the first set ([ADR 0014](../adr/0014-standard-record-fields.md), issue #148): record ownership and sharing beyond the first slice of [ADR 0016](../adr/0016-record-sharing.md) (#157: criteria- and owner-based sharing rules, public groups, queues as owners, and implicit sharing from child records), `touched_at` filters for incremental sync across every record API (#120), and per-member last viewed and last referenced timestamps with the recently viewed service.
- Object-store storage (issue #192): a kernel file port on local disk and S3-compatible stores (SeaweedFS and Garage self-hosted, R2 or B2 hosted; [ADR 0013](../adr/0013-swappable-storage-backends.md), "supported free backends"), a check that runs the PostgreSQL store suites against managed providers before they are listed, Parquet/Iceberg analytics and archives, and a spike of the Contacts store on an embedded engine over object storage, judged by the existing conformance suite.
- An admin and developer CLI (#193), rendered with rs-rich: manifest validation with errors shown at their source line, migration status, plugin capability checks, workspace health (forced RLS, record counts, evidence-table size), query results as tables, and progress for bulk and restore jobs. Every command has plain and `--json` output for scripts. It reaches workspaces only through the API with OAuth or through the migrator role, and the engine and phone build never depend on it.
- Plugins extending other plugins, as proposed in [ADR 0012](../adr/0012-plugin-extensions.md): manifest declarations for extension fields, related lists, actions and new objects, with one plugin able to extend several hosts (issue #110); namespaced extension columns and an extension-value port in Contacts; the kernel field service and merged resource metadata; extension plan review, disable, 30-day removal retention, export and purge; and host-upgrade compatibility checks that pause broken contributions.

## Later — Service operations

**Outcome:** extend the platform beyond CRM while preserving plugin ownership and tenant isolation.

- Address fields (ADR 0041, slice 1, delivered): a structured `address` field type on both stores, validated per part with an ISO 3166-1 country and optional coordinates, filtered by locality, region, postcode and country, searched by its text, read by formulas as one line, synced to devices, and in the web form ordered and labelled by country with an Open in Maps link. Follow-ups:
  - the device shell's maps hand-off: a member's maps app preference on the phone (Apple Maps by default; Google Maps and Waze when installed, through `comgooglemaps://?daddr=` and `waze://?ll=` / `?q=`, with `LSApplicationQueriesSchemes` in the iOS `Info.plist` for `canOpenURL`), reached through the `system` native plugin so the web app's Open in Maps opens the chosen app; until then the phone opens the same https Maps link as the web;
  - grouping and sorting by an address part in queries and reports, and selecting a part (`query.address_part_unsupported` today);
  - formula functions that read one part (an `ADDRESS_PART(field, 'locality')`), beyond the address's one-line text;
  - country-specific required parts enforced by the engine (the web form marks them, the engine requires none);
  - masking an address whole (`••••`, coordinates included) once ADR 0038 §3 masking is in the engine; the web already shows a masked value without a Maps link;
  - the assistant bridge filtering on address parts (it tests an address for a value only).
- Beyond [ADR 0041](../adr/0041-field-service.md)'s field service application: dispatch, engineers, skills, territories, and availability.
- Assets, inspections, planned maintenance, service history, customer sites, inventory, purchasing, and job parts.
- Quote-to-job and contract/invoice integration points.
- An offline-capable field PWA with tenant-scoped sync cursors, selective projection, and conflict handling.
- Object-storage and performance profiles for attachments, photos, exports, asset histories, and mobile workloads.

## Later — Governed intelligence

**Outcome:** make AI a governed plugin capability rather than a kernel privilege.

- Model-provider, retrieval, and vector-store adapters controlled by tenant AI policy.
- AI assistants and agents with explicit tool grants, human approval gates, audit trails, and rate limits.
- Data minimisation/redaction, prompt/tool/version audit, evaluation harnesses, residency policy, and cost attribution.

## Cross-roadmap non-goals until explicitly promoted

- A microservice per plugin by default.
- Full marketplace installation or remote secret brokering before artifact and capability governance are mature.
- Arbitrary third-party JavaScript in the authenticated web origin.
- Claims of exactly-once event delivery.
- An untyped EAV model for business data. Metadata-driven objects over typed, validated generic storage were promoted by [ADR 0015](../adr/0015-metadata-driven-objects.md).
- Autonomous AI agents without explicit tool capabilities and human approval gates.
