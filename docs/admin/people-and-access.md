# People and access

**Who may do this:** adding people and roles needs access to the server's
database. The rest is in **Settings**, with the permission named below.
**Phone-only workspace:** no. Its owner is the only member and may do
everything.

What a member can do is decided in this order:

1. Their **roles** give them permissions, and access to each kind of record.
2. **Record access** decides which of those records they see.
3. **Field permissions** can hide a field or make it read-only.

The server checks all three on every request, and a phone checks them again
on its own copy.

## Add a member

There is no screen or API for this yet. An operator does it in the database.

1. Ask the person to sign in once, through your identity provider. That
   creates their account. They see "No workspaces are available for this
   account."
2. Connect to the `platform` database as `platform_migrator`, and look up the
   workspace, the person and the role:

   ```sql
   SELECT id, display_name FROM tenants;
   SELECT id, display_name, email FROM users;
   SELECT id, name FROM roles WHERE tenant_id = '<workspace id>';
   ```

3. Add the person to the workspace and give them the role:

   ```sql
   BEGIN;
   INSERT INTO memberships (tenant_id, user_id)
   VALUES ('<workspace id>', '<user id>');
   INSERT INTO user_roles (tenant_id, user_id, role_id)
   VALUES ('<workspace id>', '<user id>', '<role id>');
   COMMIT;
   ```

::: warning Take care
These changes skip the checks and the audit record that the app makes. Check
the ids before you commit, and keep your own note of what you changed.
:::

To take someone out, delete their rows from `user_roles` and `memberships`.
Their devices erase their copy of the workspace the next time they connect.
To record that you did it, revoke them first in **Settings → Devices**.

## Create a workspace or a role

This is also done in the database. The statement below makes a workspace with
an administrator role that holds every permission; add its first member as
above. Use new ids of your own: any UUID that is not in use.

```sql
BEGIN;
INSERT INTO tenants (id, display_name)
VALUES ('<new workspace id>', 'Northstar');
INSERT INTO roles (tenant_id, id, name)
VALUES ('<new workspace id>', '<new role id>', 'Administrator');
INSERT INTO role_permissions (tenant_id, role_id, permission_id)
SELECT '<new workspace id>', '<new role id>', id FROM permissions;
COMMIT;
```

For a smaller role, name the permissions you want instead of selecting all of
them. A later version may bring new permissions, which roles you made do not
receive by themselves.

## Permissions

| Permission | What it allows |
| --- | --- |
| `platform.workspaces.read` | Open the list of one's workspaces |
| `objects.manage` | Create and change objects, fields and access; change the time zone and how long drafts are kept |
| `ui.metadata.manage` | Publish changes to pages |
| `reports.manage` | Share reports, and change or delete anyone's |
| `records.view_all` | Read every record |
| `records.modify_all` | Read, change and delete every record, and delete for good |
| `records.transfer` | Give someone else's records to a new owner |
| `members.manage` | Change who reports to whom |
| `platform.plugins.manage` | Turn plugins on and off, and approve what they may use |
| `workspace.settings.manage` | Choose the theme members see first |
| `maps.settings.manage` | Turn address lookup on or off |
| `contacts.export.manage` | Allow **Add to Contacts** |
| `devices.manage` | See and revoke every member's devices |
| `devices.energy.read` | See the battery summaries members share |
| `api_clients.manage` | Create and revoke API clients |
| `contacts.people.read`, `contacts.people.write` | Read, or change, people |
| `contacts.organisations.read`, `contacts.organisations.write` | Read, or change, organisations |
| `contacts.people.custom-fields.read`, `contacts.organisations.custom-fields.read` | Read the added fields on them |
| `contacts.settings.manage` | Change the settings of Contacts |

## Access by role

**Settings → Object Manager → the object → Access by role** (needs
`objects.manage`) sets, for each role, whether its members may **read,
create, edit** and **delete** records of that kind. Three wider rights are
there too:

- **view all** and **modify all** ignore record access for that object;
- **customise** lets the role change the object's fields, rules, quick actions
  and automations. Give it with care: automations run with full access, not
  as the member who wrote them.

## Record access

**Record settings**, on the same page (needs `objects.manage`), says who sees
a record they do not own:

- **Private**: its owner, their managers, and those it is shared with;
- **Public read only**: everyone with access to the object can see it;
- **Public read/write**: everyone with access can also edit it.

A record's own page has a **Sharing** panel to share that one record with a
member or a role. A detail record, such as a checklist item, follows the
record it belongs to.

A workspace kept only on one device has one member, so its record settings offer
only the field history.

## Who reports to whom

**Settings → Members** (needs `members.manage` to change) sets each member's
manager. Managers see and edit what their reports own, on objects that allow
it. This page only changes reporting lines; it does not add members.

## Hide a field

A field you added can name a **read permission** and a **write permission** in
Object Manager. A member without the first never sees the field: not on the
record, in search, in reports, in history, or through a formula that uses it.
