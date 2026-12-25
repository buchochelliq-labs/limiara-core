# OData endpoint strategy

OData lets reporting tools read records through a standard they already know.
Limiara offers a small, experimental part of it, as a checked view of the
records and never as access to tables.

## What works today

For people in Contacts, for members with `contacts.people.read`:

- `GET /api/v1/workspaces/{workspace_id}/odata/$metadata`
- `GET /api/v1/workspaces/{workspace_id}/odata/contacts/people`

The [Contacts API](../api/contacts.md) describes them. They are deprecated with
the rest of that API once a workspace moves to the object engine. For every
other object, use the [query route](../api/objects.md#query) of the Objects
API.

## Rules for any OData endpoint

- It belongs to one workspace, and checks the caller's permissions.
- A plugin that is off exposes nothing.
- `$metadata` lists only the fields the caller may see.
- `$filter`, `$select`, `$orderby`, `$top` and `$skiptoken` go through checked
  query builders.
- It never goes around row-level security, audit or plugin state.
