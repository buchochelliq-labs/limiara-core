# GDPR and privacy

Limiara gives you tools to handle personal data with care. It does not make you
compliant by itself, and it does not decide your lawful basis for you.

## What helps today

- **Keeping less.** You choose the fields. A field you do not need can be
  deleted, but [its values are only hidden](#deleting-a-field-or-an-object).
- **Limiting who sees it.** Roles, sharing and access per field. See
  [People and access](../admin/people-and-access.md).
- **Knowing what changed.** Tracked fields keep who changed what, and when.
- **Erasing.** A deleted record is removed for good after the
  [recycle bin's time](../admin/recycle-bin-and-backups.md#how-long-records-are-kept),
  with its history. A member with the right permission can do it at once.
- **Giving a copy.** On a server, reports and the [query route](../api/objects.md#query)
  read a person's records, and a local workspace on an iPhone can be exported as spreadsheets.
  There is no ready-made export of everything about one person.
- **Sending little elsewhere.** See
  [What goes to Apple, and when](index.md#what-goes-to-apple-and-when).

## Notes on a field

A field can say how its content is classed (`public`, `internal`, `personal` or
`sensitive`), why you keep it, for how many days, and that it is meant to be
encrypted. A field that is not public must state its purpose, and a sensitive one
must be marked for encryption.

::: warning These are notes only
Nothing is hidden, encrypted or deleted because of them yet.
[ADR 0038](../adr/0038-personal-data-protection.md) has the design that will use
them. Until then, protect such a field with a read permission.
:::

They are set [through the API](../api/objects.md#field-governance).

## What erasing does not reach

- **Backups** made before still hold the record.
- **Audit entries and events** stay; nothing deletes them by age. Those about a
  record hold ids and names of fields, not the values. The exception is an event
  that an automation publishes: it carries the values its author chose.
- **Bulk jobs** keep the rows that were sent, values included. Nothing deletes
  them yet, so an operator must do it in the database.
- **A contact saved to a phone** stays in that phone's Contacts.
- **Other systems** that received the record must erase their own copy. The
  removal is published as an event they can act on.

## Deleting a field or an object

This hides the values. It does not erase them, on a server or in a workspace kept
on a device. Only files, such as photos once those are in use, are erased: 15
days later, or on the workspace's own removal date on a device. A phone that
syncs with a server does erase its copy of a deleted field's values, but the
server keeps them.

To erase personal data, do it **before** you delete the field or the object:

- **An object:** delete its records, then delete them for good.
- **A field:** clear it on every record. If its history was tracked, the old
  values stay in the history until the record itself is deleted for good.
