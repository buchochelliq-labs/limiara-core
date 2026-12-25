# Objects and fields

**Who may do this:** `objects.manage`. A role with **customise** on an object
may change that object's own fields, but not create objects or decide access.
**Phone-only workspace:** yes.

An **object** is a kind of record, such as Vehicle or Contract. Your own
objects get lists, record pages, search, history and the recycle bin straight
away, and reports on a server.

## Create an object

1. Open **Settings → Object Manager** and choose **New object**.
2. Give it a **Label** and a **Plural label**. The **API name** is what
   formulas and integrations use.
3. Choose the **Default record access**
   ([what it means](people-and-access.md#record-access)).
4. Choose **Create object**, then add fields.

**In navigation** puts it in the menu. On a server, open **Access by role** and
give your roles access: other members see nothing of a new object until you
do.

## Fields

On the object's page, choose **New field**. The types are:

| For | Types |
| --- | --- |
| Words | Text, long text, email, phone, URL, text list (tags) |
| Numbers | Number, currency, percent |
| Yes or no, and time | Checkbox, date, date and time |
| Choices | Picklist, multi-select picklist |
| Places | Address |
| Links to other records | Lookup, master-detail, related to |
| Worked out for you | Formula, roll-up summary |

- A **lookup** points to another record. You choose what happens when that
  record is deleted: clear the field, or refuse the deletion. A filter can
  limit what may be chosen.
- A **master-detail** field makes this record part of another. It is deleted
  with it, and the same people see it.
- A **related to** field can point to records of several objects.
- A **formula** is worked out from other fields. A **roll-up summary** counts
  or adds up detail records.

A field can be required, unique, indexed for quick filters, or tracked in the
record's history.

## Delete a field or an object

Limiara tells you first what goes with a field, such as the quick actions that
set it. It refuses while something else still needs the field or the object. A
deleted field, or a deleted object with its records, **cannot be brought
back**: the recycle bin only holds records.

::: warning Deleting does not erase the values
They are hidden, but stay in the database, on a server and in a phone-only
workspace alike. If they must go, clear the field on every record, or delete the
records [for good](recycle-bin-and-backups.md#delete-for-good), first. A tracked
field's old values stay in each record's history until that record is deleted for
good. See [Privacy](../security/gdpr-and-privacy.md#deleting-a-field-or-an-object).
:::

## Fields of a plugin

Objects a plugin brings, such as Job, keep the plugin's fields. You can add
fields of your own next to them. Where a plugin allows it, you can also add
your own choices to one of its picklists, and turn off choices you do not use.
You cannot rename or delete what belongs to the plugin.

## Paths, boards and calendars

- **Path field**: choose a picklist and each record shows its stages, and the
  list gains a board with one column per stage.
- A choice can have an **outcome**, such as won or lost, which closes the
  record, and a **weight** as a percentage.
- **Calendar**: choose the fields that hold the start and the end, and the
  list can be shown as a calendar.

## Notes

**Notes** can be turned on or off per object. A member needs the right to edit
the record to add one.

## What a field is for

Through the API, a field can record whether it holds personal data, why, and
for how long. These are notes to yourself: Limiara does not yet hide, encrypt
or delete anything because of them. See
[privacy](../security/gdpr-and-privacy.md).
