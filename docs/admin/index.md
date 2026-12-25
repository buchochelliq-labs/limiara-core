# Administrator's guide

These pages are for whoever sets up a workspace: its people, its objects and
its settings. Each says who may do a task, and whether it works in a
**phone-only workspace**, one kept on a single device with no server.

| To do this | You need | In a phone-only workspace |
| --- | --- | --- |
| [Add members and roles](people-and-access.md) | Access to the server's database | No: you are the only member |
| [Decide who sees which records](people-and-access.md#record-access) | `objects.manage` | No |
| [Change who reports to whom](people-and-access.md#who-reports-to-whom) | `members.manage` | No |
| [Add objects](objects-and-fields.md) | `objects.manage` | Yes |
| [Add fields](objects-and-fields.md#fields) | `objects.manage`, or **customise** on the object | Yes |
| [Write validation rules](rules-and-automations.md#validation-rules) | The same | Yes |
| [Set up quick actions](rules-and-automations.md#quick-actions) | The same | No: the ones a feature brings can be used |
| [Set up automations](rules-and-automations.md#automations) | The same, and `objects.manage` to write to another object | No |
| [Change a prepared message](rules-and-automations.md#prepared-messages) | `objects.manage` | Yes |
| [Turn plugins on or off](plugins.md) | `platform.plugins.manage` | Yes, under **Features** |
| [Change workspace settings](settings-and-languages.md) | Depends on the setting | Most |
| [Choose a language or theme](settings-and-languages.md#languages) | Anyone, for themselves | Yes |
| [See and revoke devices](devices.md) | `devices.manage`; your own needs nothing | No |
| [Restore deleted records](recycle-bin-and-backups.md) | The right to delete that record | Yes |
| [Delete records for good](recycle-bin-and-backups.md#delete-for-good) | `records.modify_all` | Yes |
| [Back up](recycle-bin-and-backups.md#backups) | The server's operator | On an iPhone only, by its owner |
| [Create API clients](plugins.md#api-clients) | `api_clients.manage` | No |

Names such as `objects.manage` are **permissions**. A member has the
permissions of all their roles.
[People and access](people-and-access.md#permissions) lists them all.

::: tip On a phone that syncs with a server
You can work with records there, but not change how the workspace is set up.
Set it up in a browser; each phone receives the change when it next syncs.
:::

## Not possible yet

- There is no screen or API for adding members, roles or workspaces.
- There is no screen for turning plugins on for a server workspace, or for API
  clients. Both work through the API.
- **Manage features** in the feature menu opens Settings, which has no such
  page yet.
- **Object Manager**, **Query** and **Reports** are in English only.
