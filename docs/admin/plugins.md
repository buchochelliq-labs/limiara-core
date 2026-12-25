# Plugins and API clients

## Plugins

A plugin brings a feature: Contacts, Sales, Field Service, Activities or
Themes. Members see its pages only while it is on.

**Turning a plugin off keeps its records.** They come back when it is on
again. Meanwhile its records in the recycle bin are not removed either.

### In a phone-only workspace

Open the workspace and choose **Features** in its bar. The owner turns each one
on or off there, or under **Start with** when creating the workspace.

### On a server

**Who may do this:** `platform.plugins.manage`. There is no screen yet; use the
API while signed in. For example, to turn on Field Service:

```sh
curl --request POST --cookie "platform_session=$SESSION" \
  "$LIMIARA/api/v1/workspaces/$WORKSPACE/plugins/platform.fieldservice/enable"
```

`$LIMIARA` is your server's address and `$WORKSPACE` the workspace's id.
`$SESSION` is the value of your own `platform_session` cookie: it is as good
as your password while it lasts, so do not share it or save it in a file.
`disable` instead of `enable` turns it off, and
`GET .../workspaces/{workspace}/plugins` lists them with their state.

| Plugin | Id |
| --- | --- |
| Contacts | `platform.contacts` |
| Activities | `platform.activities` |
| Sales | `platform.sales` |
| Field Service | `platform.fieldservice` |
| Themes | `platform.themes` |

Then give your roles access: nobody but members with `records.view_all` or
`records.modify_all` sees a new plugin's records until you do
([Access by role](people-and-access.md#access-by-role)).

### What a plugin may use

A plugin must declare what it uses, such as the events it receives. Turning it
on for the first time approves what that version declares. If a later version
asks for more events, they wait until someone with `platform.plugins.manage`
approves them, with a reason, through
`POST .../plugins/{plugin}/capabilities`
([how it works](../adr/0040-plugin-capability-grants.md)).

### Which plugins a server offers

The operator lists them in the
[configuration](../operations/configuration.md), and a plugin with tables of
its own also needs its [migrations](../operations/migrations.md) run. Plugins
are part of the server's own build; there is no store to install them from.

## API clients

**Who may do this:** `api_clients.manage`. **Phone-only workspace:** no.

An API client lets another system read and change records as one member, with
exactly that member's access. Make a member for the purpose, with only the
access it needs. There is no screen yet; create, list and revoke clients
[through the API](../api/objects.md#api-clients). The secret is shown once. A
workspace can have 20 active clients.
