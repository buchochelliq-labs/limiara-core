# What protects your data

This page is for anyone who trusts Limiara with their records, or runs it for
others. It says what is in place today and what is still open. Each part links
to the decision behind it.

Limiara has no stable release yet, and no outside security review is on record
in this repository. Decide with that in mind what you put in it.

## On a server

- **Workspaces are kept apart by the database itself.** Every row carries its
  workspace, and PostgreSQL refuses rows of any other, even if the program has a
  mistake. Tests try to cross that line on every change.
  ([ADR 0003](../adr/0003-postgresql-rls-tenancy.md))
- **Signing in is your identity provider's job.** Limiara has no passwords. It
  keeps only a hash of each session's token, and the browser's cookie cannot be
  read by scripts.
- **Every request is checked again:** the member's permissions, the sharing of
  the record, and the access to each field. A hidden field is hidden in search,
  reports, history and formulas too.
  ([Sharing](../adr/0016-record-sharing.md),
  [field access](../api/objects.md#field-permissions))
- **Changes leave a trace.** Changes to records, access and plugins write an
  audit entry that the running server can neither alter nor delete.
- **Plugins are held to the same rules**, and events they newly ask for wait
  for an administrator. ([ADR 0010](../adr/0010-plugin-execution-context.md),
  [ADR 0040](../adr/0040-plugin-capability-grants.md))
- **The program's database accounts are limited.** None can change the
  structure of the database or skip the checks above.

The operator must do the rest: HTTPS, secure cookies, encrypted disks, their own
passwords and secrets, and tested [backups](../operations/backup-restore.md).
The [configuration](../operations/configuration.md) page has the settings.

## On a phone or computer

- **Each workspace is encrypted** with a random key of its own, kept in the
  device's keychain. Local workspaces also use iOS's strongest file
  protection: they close when the phone locks.
  ([ADR 0024](../adr/0024-limiara-on-device.md))
- **A synced phone holds only what its member may see.** Access taken away on
  the server is taken away on the phone at its next sync.
- **A lost phone can be revoked.** It destroys its key and erases its copy when
  it next connects. If it never does, the copy locks after 14 days without
  the server, unless the operator chose another time.
  ([ADR 0029](../adr/0029-device-sign-in.md))
- **No script from elsewhere runs in the app**, and it opens no network port.
- **Deleting a local workspace, backing it up and exporting it** ask for Face ID,
  Touch ID or the passcode.

A browser keeps unsaved form entries encrypted, and the key goes when the
member signs out. ([ADR 0036](../adr/0036-record-drafts.md))

## Backups

- A phone's backup is encrypted before it leaves the app. Its key exists in the
  phone's keychain and in the recovery key you write down. iCloud Keychain can
  keep it too, only if you turn that on.
- An export as spreadsheets is **not** encrypted. The app says so first.
- A server backup holds everything. Whoever makes it must encrypt it and keep it
  safe.

## What goes to Apple, and when

| What | When | What is sent |
| --- | --- | --- |
| Address suggestions | While you type in the address box, unless the workspace turned it off | Only what is typed there |
| Map | While a map is open | The area shown, so Apple can draw it. No names |
| Notifications | On a server with push set up | The workspace's id. Never a name, a record or a count |
| iCloud Keychain | Only if you turn it on | The backup key, protected by Apple's own encryption |
| A backup in iCloud Drive | Only if you choose that folder | The encrypted file |

These stay on the phone: speech turned into text, your position, customers
picked from or saved to your Contacts, and reminders. Texts on the lock screen
name no customer and no address.

The phone's assistant can reach records only where an administrator allowed it.
Putting them in the phone's own search index also needs the member's yes, on that
phone. That index is protected by the phone, not by the workspace's key.

## Still open

| What | Where it stands |
| --- | --- |
| Masking and encrypting fields marked as sensitive | Designed, not built. The mark is only a note today ([ADR 0038](../adr/0038-personal-data-protection.md)) |
| Access by area, and a log for security review | Designed, not built ([ADR 0039](../adr/0039-object-areas-and-administration.md)) |
| Adding and removing members in the app, with an audit entry | Not built. It is done [in the database](../admin/people-and-access.md) |
| Deleting data by its own retention period | Not built. Only the recycle bin removes records by age |
| Running code of plugins you do not trust | Not possible yet. Every native plugin is fully trusted |
| Checking signatures and dependencies of plugins | Partly: the server checks each plugin's origin and fingerprint, not its signature ([Supply chain](../plugins/supply-chain.md)) |
| A content security policy for the web app | The device app has one. The web container here sets none: add one in your proxy |
| A private way for anyone to report a weakness | Not set up yet. See [Support](../support/index.md) |

The [threat model](../threat-model/phase-1.md) goes through the same ground
threat by threat, and [Privacy and data protection](gdpr-and-privacy.md) says
what helps with personal data.
