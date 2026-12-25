# Threat model

What could go wrong, what stands in the way today, and what is still missing.
It is written for reviewers and for people who run a server.
[What protects your data](../security/index.md) says the same in plainer words.

The page keeps its old address, from the project's first phase. It describes
the current code.

## What is protected

Records and files of a workspace; who may see them; sign-in sessions; device and
backup keys; the audit trail; and the plugins and builds that people trust.

## Threats and controls

| Threat | In place | Missing |
| --- | --- | --- |
| One workspace reads another's data | Forced row-level security in PostgreSQL on every table of a workspace's data, set to the workspace the request was checked for; limited database roles; and tests that try to cross over ([ADR 0003](../adr/0003-postgresql-rls-tenancy.md)) | Accounts, sessions and the plugin catalogue are shared tables without it |
| A member sees or does too much | Permissions, sharing and field access in one engine, checked on every request, on server and device ([ADR 0016](../adr/0016-record-sharing.md)) | Access by area ([ADR 0039](../adr/0039-object-areas-and-administration.md)) |
| Someone guesses an id | Records the caller cannot read answer exactly as records that do not exist | |
| A session is stolen | Sign-in through the identity provider with PKCE; only a hash of the token is kept; a cookie scripts cannot read; expiry | |
| Another site acts as the member | By default the session cookie is `SameSite=Lax`: browsers do not send it with another site's forms, frames or scripts | It is sent when someone follows a link from another site. An operator can change the setting |
| Script runs in the web app | No third-party script, and plugin data is shown as text | A content security policy from the web container; operators add one |
| A plugin oversteps | Its own database context, approval of new events, and the same checks as members ([ADR 0010](../adr/0010-plugin-execution-context.md), [ADR 0040](../adr/0040-plugin-capability-grants.md)) | Native plugins are trusted code. The sandbox for others does not run them yet |
| A plugin is replaced or tampered with | Reserved names, trusted origins and a fingerprint of the loaded file ([Supply chain](../plugins/supply-chain.md)) | Signature checks and dependency scanning |
| A migration is altered | A checksum per applied migration, and a lock so that only one run changes the database | Plugin migrations run with the same role as the core's |
| An event is lost, repeated or forged | Saved with the change, published at least once, checked against its subject, and handled once per receiver ([Events](../api/events.md)) | |
| A phone is lost | Encryption with a key in the keychain, revocation, and a time limit offline ([ADR 0029](../adr/0029-device-sign-in.md)) | A phone that never connects is only locked, not erased. After 30 days without connecting, the copy is erased at the next connection, unsent changes included |
| A notification gives something away | It carries the workspace's id only ([ADR 0030](../adr/0030-push-notifications.md)) | |
| A backup leaks | Phone backups are encrypted and need the recovery key | A server's backup is protected by whoever keeps it |
| A backup is swapped or does not fit | A manifest with the dump's fingerprint, and checks before and after a restore ([Backup and restore](../operations/backup-restore.md)) | |
| Logs or errors give data away | Stable error codes, and health answers with component names only | |

## Record drafts in the browser

Record drafts (ADR 0036) make the authenticated origin keep record values on disk for the first time: what a member read and typed into a record form, in IndexedDB, until they save, discard, sign out or it expires (7 days by default, at most 90). Each draft is encrypted with AES-256-GCM under a non-extractable per-workspace key derived (HKDF-SHA-256) from a random per-browser key that the server holds in `draft_keys` and returns only to a browser session of the same user, with `Cache-Control: no-store`. The key lives in page memory only; the associated data binds each payload to its member, workspace and draft id. Plain metadata (ids, the draft key of record ids and API names, times, sizes) stays readable so expiry and clearing work without the key.

What this protects: a copy of the browser profile, or a later user of the same computer account, once the member's session has ended; sign-out deletes the drafts and then the key, so an interrupted deletion still leaves nothing readable; a different member signing in clears the previous member's drafts before anything renders, and could not decrypt them anyway. What it does not protect: someone using the member's live session in the same browser, or script running in the origin, which could read the form itself; the rule against third-party script in the authenticated origin (ADR 0005), and a content security policy where one is set, remain the defence there. A database copy holds the per-browser keys but no drafts, which never reach the server. Browsers may evict drafts under storage pressure; they are best-effort.

