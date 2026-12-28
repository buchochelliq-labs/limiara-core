# What protects your data

This page is for anyone who trusts Limiara with their records, or runs it for
others. It says what is in place today and what is still open. Each part links
to the decision behind it.

Limiara has no stable release yet, and no outside security review is on record
in this repository. Decide with that in mind what you put in it.

## On a server

- **Workspaces are kept apart by the database itself.** Every row of a
  workspace's data carries its workspace, and PostgreSQL shows a request only the
  rows of the workspace it was checked for. The program still has to check that
  the member belongs there. Tests try to cross that line on every change.
  Accounts, sessions, sign-ins under way and the list of plugins are shared by
  the whole server, so this does not cover them.
  ([ADR 0003](../adr/0003-postgresql-rls-tenancy.md))
- **Signing in is your identity provider's job.** Limiara has no passwords. It
  keeps only a hash of each session's token, and the browser's cookie cannot be
  read by scripts.
- **Every request is checked again:** the member's permissions, the sharing of
  the record, and the access to each field. A hidden field is hidden in search,
  reports, history and formulas too.
  ([ADR 0016](../adr/0016-record-sharing.md),
  [field access](../api/objects.md#field-permissions))
- **Changes leave a trace.** Changes to records, access and plugins write an
  audit entry that the running server can neither alter nor delete.
- **Plugins are held to the same rules**, and events they newly ask for wait
  for an administrator. ([ADR 0010](../adr/0010-plugin-execution-context.md),
  [ADR 0040](../adr/0040-plugin-capability-grants.md))
- **The accounts the running server uses in the database are limited.** None can
  change the structure of the database or skip the checks above. Migrations use
  another account, which can.

The operator must do the rest: HTTPS, secure cookies, encrypted disks, their own
passwords and secrets, and tested [backups](../operations/backup-restore.md).
The [configuration](../operations/configuration.md) page has the settings.

## On a phone or computer

- **Each workspace is encrypted** with a random key of its own, kept in the
  device's keychain. On an iPhone, local workspaces also use iOS's strongest file
  protection: they close when the phone locks.
  ([ADR 0024](../adr/0024-limiara-on-device.md))
- **On Linux the key is kept only until you log out**, or about three days where
  there is no login session. A local workspace is lost with it, so do not keep
  real data there.
- **A synced phone holds only what its member may see.** Access taken away on
  the server is taken away on the phone at its next sync.
- **A lost phone can be revoked.** It destroys its key and erases its copy when
  it next connects. If it never does, the copy locks after 14 days without
  the server, unless the operator chose another time. After 30 days without
  connecting it must sign in again, and the app erases its copy when it next
  connects, with any changes not yet sent.
  ([ADR 0029](../adr/0029-device-sign-in.md))
- **No script from elsewhere runs in the app.** It opens no port to the network.
  While you sign in on a computer, it waits for the browser's answer on
  `127.0.0.1:47185`, which only that computer can reach.
- **Deleting a local workspace, backing it up and exporting it** ask for Face ID,
  Touch ID or the passcode. They work on an iPhone
  only. On Android and on a computer, if the device is lost, so is the local
  workspace.

A browser keeps unsaved form entries encrypted, and the key goes when the
member signs out. ([ADR 0036](../adr/0036-record-drafts.md))

## Backups

- An iPhone's backup is encrypted before it leaves the app. Its key exists in the
  phone's keychain and in the recovery key you write down. iCloud Keychain can
  keep it too, only if you turn that on.
- An export as spreadsheets is **not** encrypted. The app says so first.
- **The phone's own backup** (iCloud or a computer) is something else. The app does
  not keep its workspaces out of it, so it may hold the encrypted files. Nor does
  the app ask for their keys to stay on that one phone. Nobody has tested what a
  restored phone can open, so do not count on it.
- A server backup holds everything. Whoever makes it must encrypt it and keep it
  safe.

## What goes to Apple, and when

| What | When | What is sent |
| --- | --- | --- |
| Address suggestions | While you type in the address box, unless the workspace turned it off | What is typed there, and the suggestion you tap. With a house number go the street and town you picked before it. With what is typed goes a region as wide as a country: the one of the workspace's time zone or, while none is chosen, the one picked as Region in the iPhone's Settings. It never comes from the phone's position, time zone, network or SIM. No region for a country outside [the twelve](../admin/settings-and-languages.md#for-the-whole-workspace), or a phone with no Region |
| Map | While a map is open | The area shown, so Apple can draw it. No names |
| Map positions | Only with it on for the workspace: when a member opens a map of their schedule or uses the arrival question, even with the map closed | The addresses of their visits, today's and later ones. Never a name |
| Route after On my way | Once for each route you ask for in the iPhone app: only with **Map positions** on for the workspace, and after your own yes | Where the phone is, and the visit's address or its coordinates |
| Directions and Open in Maps | When you choose one, in the app or in a browser | The address, its coordinates, or both. In the iPhone app, Navigate and Directions send them to Google Maps or Waze instead, if you chose that app |
| Notifications | On a server with push set up | The workspace's id. Never a name, a record or a count |
| iCloud Keychain | Only if you turn it on | The backup key, protected by Apple's own encryption |
| A backup in iCloud Drive | Only if you choose that folder | The encrypted file |

Apple does not get these from the app: speech, which becomes text on the phone,
and reminders. It gets your position only for that route. Limiara never receives
or stores it.

A customer you pick from your Contacts becomes a record. In a workspace on a
server it goes to the server like any other. One you save to your Contacts goes
wherever your phone syncs its contacts, such as iCloud.

Texts on the lock screen name no customer and no address.

The phone's assistant can reach records only where an administrator allowed it.
Putting them in the phone's own search index also needs the member's yes, on that
phone. That index is protected by the phone, not by the workspace's key.

## Still open

| What | Where it stands |
| --- | --- |
| Masking and encrypting fields marked as sensitive | Designed, not built. The mark is only a note today ([ADR 0038](../adr/0038-personal-data-protection.md)) |
| Access by area, and a log for security review | Designed, not built ([ADR 0039](../adr/0039-object-areas-and-administration.md)) |
| Adding and removing members in the app, with an audit entry | Not built. It is done [in the database](../admin/people-and-access.md) |
| Deleting data by its own retention period | Not built. Only the recycle bin removes records by age. Events, audit entries, bulk jobs and the values of deleted fields stay ([Privacy](gdpr-and-privacy.md#what-erasing-does-not-reach)) |
| Backing up a local workspace on Android or a computer | Not built |
| Running code of plugins you do not trust | Not possible yet. Every native plugin is fully trusted |
| Checking signatures and dependencies of plugins | Partly: the server checks each plugin's origin and fingerprint, not its signature ([Supply chain](../plugins/supply-chain.md)) |
| A content security policy for the web app | The device app has one. The web container here sets none: add one in your proxy |
| A private way for anyone to report a weakness | Not set up yet. See [Support](../support/index.md) |

The [threat model](../threat-model/phase-1.md) goes through the same ground
threat by threat, and [Privacy and data protection](gdpr-and-privacy.md) says
what helps with personal data.
