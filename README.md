# Limiara

Limiara is an open platform for running a small business that looks after
customers: the people you know, the work you have won, the jobs and visits
booked, and the notes and tasks around them. You can run it on your own
server, or start on one phone with no server and no account.

It is for:

- people who do the work and want their day, customers and jobs in one place;
- people who run a server for a team and want to keep their own data;
- developers who want to build on objects, plugins and open APIs.

Limiara is in active development. There is no stable release yet.

## What works now

- **Contacts, Sales, Field Service, Activities and Themes**, each a plugin
  you turn on for a workspace.
- **Your own objects**: fields, validation rules, formulas, roll-ups, quick
  actions, automations, reports, search and history, set up without code.
- **Access control**: roles, sharing, and read and write access per field.
- **An app shell** for iPhone, Android and desktop. It keeps an encrypted copy
  of a server workspace and works offline, or holds a workspace of its own
  that never leaves the device. The iPhone app has the most built and is the
  one measured and packaged for testing.
- **Encrypted backups** of a workspace kept on an iPhone, and checked backup
  and restore for a server. A workspace kept on Android or a computer
  [cannot be backed up](docs/product/overview.md#what-works-on-which-device).
- **APIs**: records, queries, bulk jobs, a change feed, and API clients.

## What does not work yet

- No screen, and no API, creates a workspace, invites a member, or creates and
  assigns a role on a server. An operator does it
  [in the database](docs/admin/people-and-access.md).
- The web app has no sign-in button: open `/auth/oidc/login` on its address.
- Photos and signatures on records are being built.
- Quotes and invoices are not built.
- Plugins run as trusted Rust code. The sandbox for WebAssembly plugins and
  the runner for external service plugins are not ready.
- No Kubernetes package is supplied.

The [overview](docs/product/overview.md) says more, and the
[roadmap](docs/roadmap/README.md) has what comes next.

## Start it

**The whole server**, with Docker and Docker Compose:

```bash
bash scripts/integration-stack.sh up
```

Then open `http://localhost:3000/auth/oidc/login` and sign in as `member`
with the password `local-password`. These are test accounts, for your own
computer only. [Get started](docs/guide/getting-started.md) takes you on from
there, and [local startup](docs/operations/local-startup.md) helps when
something does not come up.

**The web app alone**, with example data and no server:

```bash
pnpm install --frozen-lockfile
pnpm --filter web dev
```

**The app for phones and desktops**: see
[its README](apps/device-shell/README.md).

## What is in the repository

| Folder | What it holds |
| --- | --- |
| `apps/api` | The HTTP server |
| `apps/worker` | Background work: events, automations, bulk jobs, notifications, clean-up |
| `apps/web` | The React app, used in the browser and inside the device app |
| `apps/device-shell` | The app for iPhone, Android and desktop |
| `apps/plugin-runner` | The future home of sandboxed plugins; it only proves refusals today |
| `apps/docs`, `apps/docs-zensical` | Two builds of the documentation in `docs/` |
| `crates/` | The platform: the object engine, database, permissions, events, plugins and the device's own services |
| `plugins/` | Contacts, Sales, Field Service, Activities, Themes and a WebAssembly example |
| `infra/`, `config/`, `scripts/` | Database set-up, configuration and test scripts |

The [architecture overview](docs/architecture/index.md) shows how the parts
fit together.

## Check a change

```bash
cargo build --workspace --locked
cargo fmt --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
pnpm install --frozen-lockfile
pnpm typecheck
pnpm test
pnpm lint
pnpm build
pnpm docs:check
```

CI uses Rust 1.95.0, Node.js 22 and pnpm 9.12.0. `pnpm docs:check` needs a
browser for Playwright.

CI runs on each pull request and on `main`, and a newer push stops the run
before it. The `ios` and `android` workflows run on a simulator and an
emulator every night on `main`. For a change to the device code, add the
`device-tests` label to its pull request, or run them by hand on the branch.

## Documentation

Everything is in [`docs/`](docs/index.md):

- [Overview](docs/product/overview.md): what Limiara does today
- [Get started](docs/guide/getting-started.md)
- [Administrator's guide](docs/admin/index.md)
- [Architecture](docs/architecture/index.md) and
  [decisions](docs/adr/)
- [Security](docs/security/index.md)
- [Running a server](docs/operations/configuration.md)
- [Building a plugin](docs/plugins/native-plugin.md)
- [What's new](docs/releases/whats-new.md)
- [Contributing to the documentation](docs/contributing/documentation.md)

In code comments, migrations and older pages, some issue numbers written `#N`
belong to the project's earlier tracker. Open issues were carried over with
new numbers, and each names its earlier one.

## Get help

See [support and issue reporting](docs/support/index.md). Do not put
exploit details, tokens or personal data in a public issue.

## Licence

Limiara is licensed under the [Apache License 2.0](LICENSE).
