# Get started

Choose what you came for:

- [Use the app on one phone or computer](#use-it-without-a-server)
- [Run a server](#run-a-server)
- [Build a plugin](#build-a-plugin)
- [Contribute](#contribute)

There is no download page yet. Each way starts from a copy of the
repository:

```sh
git clone https://github.com/buchochelliq-labs/limiara-core.git
cd limiara-core
```

## Use it without a server

::: warning Only an iPhone can back up what you keep without a server
On Android and on a computer, a workspace kept on the device cannot be backed up, exported or deleted from the app: if the device is lost, so is the workspace.
On Linux its key is kept only until you log out, or about three days where there is no login session, and the workspace is lost with it. Do not keep real data there.
:::

You need the app. Build it as its
[README](https://github.com/buchochelliq-labs/limiara-core/blob/main/apps/device-shell/README.md)
says, or, if you work on the project, install a
[test build for iPhone](../operations/testflight.md).

1. Open the app. The sign-in screen lists the local workspaces on this device.
2. Choose **Create a local workspace** and give it a name and your own name.
3. Under **Start with**, choose the features you want. You can change them
   later under **Features**, in the bar of the open workspace.
4. On an iPhone, make a backup soon: open **Backups**, make the recovery key and write it
   down. It is shown once. See
   [Recycle bin and backups](../admin/recycle-bin-and-backups.md).

Then follow [Using Limiara](using/index.md), from your first customer to your first
finished visit. See also
[what works on which device](../product/overview.md#what-works-on-which-device).

To look around first, the same screen opens a demonstration workspace. It
starts afresh each time the app opens.

## Run a server

You need Docker with Docker Compose. From the repository:

```sh
bash scripts/integration-stack.sh up
```

The first start builds everything, so it takes a while. It returns once every
service is healthy.

1. Open `http://localhost:3000/auth/oidc/login`. The web app has no sign-in
   button yet, so start from this address.
2. Sign in as `member` with the password `local-password`. You are the
   administrator of an example workspace.
3. [Turn on the plugins](../admin/plugins.md) you want.

`bash scripts/integration-stack.sh down` stops it and keeps the data;
`reset` deletes the data too.

::: warning For your own computer only
The accounts, passwords and secrets in the example are public. Before anyone
else can reach a server, set your own through the
[configuration](../operations/configuration.md), use HTTPS, and connect a real
identity provider.
:::

If something does not come up, see
[Local startup and diagnostics](../operations/local-startup.md). To run a real
server, read [Configuration](../operations/configuration.md),
[Migrations](../operations/migrations.md) and
[Backup and restore](../operations/backup-restore.md) next. No Kubernetes
package is supplied yet.

## Build a plugin

A plugin that only adds objects, pages and cards is one file, `plugin.toml`.
Sales and Field Service are made that way.

1. Read [how the parts fit together](../architecture/index.md#plugins).
2. Follow [Declaring objects](../plugins/objects.md), with
   `plugins/sales/plugin.toml` open beside it.
3. Add code only when you need it: [Native plugins](../plugins/native-plugin.md)
   for the server, [Device plugins](../plugins/device-plugins.md) for the app.

To connect another system instead, use the [Objects API](../api/objects.md)
with an [API client](../api/objects.md#api-clients).

## Contribute

You need Node.js 22, pnpm 9.12.0 and Rust 1.95.0.

```sh
pnpm install --frozen-lockfile
cargo fetch --locked
```

See the web app with stand-in workspaces, without a server:

```sh
pnpm --filter web dev
```

This shows the shell. It does not connect to a server, so pages that read
records say that they could not load.

Preview these pages while you edit them:

```sh
pnpm --filter docs dev
```

Before you propose a change, run the checks listed in the
[README](https://github.com/buchochelliq-labs/limiara-core/blob/main/README.md#check-a-change).
For documentation alone:

```sh
pnpm --filter docs test
pnpm --filter docs build
```

[Contributing documentation](../contributing/documentation.md) has the rules
for pages, and the [decisions](../adr/0001-modular-monolith-first.md) explain
why things are built as they are.
