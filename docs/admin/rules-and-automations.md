# Rules, quick actions and automations

**Who may do this:** `objects.manage`, or **customise** on the object, unless a
section says otherwise. All of it is on the object's page in **Settings →
Object Manager**.
**Phone-only workspace:** validation rules and message texts, yes. Quick
actions and automations cannot be set up there, but those that a feature
brings do run.

Which one do you need?

- To stop a mistake being saved, write a **validation rule**.
- To save members typing, give them a **quick action**.
- To have something happen by itself, set up an **automation**.

All three use [formulas](../adr/0021-formulas-and-validation-rules.md), such
as `custom:amount > 1000`.

## Validation rules

Choose **New rule** and give:

- a **Rule name**;
- an **Error condition**: a formula that is true when the record is *wrong*;
- an **Error message** that says how to put it right;
- where to show it: on one field, or on the whole record.

A rule is checked on every save, whether it comes from the app, an
integration or an automation. It does not check records already saved until
someone changes them. Turn a rule off with **Active**.

## Quick actions

A quick action is a button on a record. It either **updates fields of this
record** or **creates a related record**.

Choose **New quick action**, then the fields to ask for and the **presets**, the
values it fills in by itself. Members only see an action they are able to
complete: one that sets a field they may not change is not offered.

## Automations

Choose **New automation**. You decide three things:

1. **Runs when**: a record is created, updated, deleted or restored. A formula
   under **Only when** can narrow it.
2. **When it acts**:
   - *Before the record is saved*: sets fields on the record itself.
   - *After the record is saved*: creates or updates other records. If it
     fails, the member's save fails too.
   - *In the background*: shortly after. The save does not wait.
   - *On a schedule*: at a time counted from a date on the record, or from the
     save.
3. **Actions**: what it does. Besides setting fields and creating or updating
   records, it can publish an event for other systems.

Background and scheduled work is tried up to five times. The page lists each
automation's runs from the last 30 days and its queued jobs, and you can retry
a failed job there.

::: warning Automations have full access
They can read and write fields and records the member who caused them cannot.
Creating records on another object, or changing records a lookup points to,
needs `objects.manage`.
:::

Deleting an automation is for good. What it already did stays.

## Prepared messages

Some actions, such as **On my way** on a visit, prepare a text for the member to
send from their own phone. Limiara sends nothing itself.

**Who may change the text:** `objects.manage`. In Object Manager, open the
object and find **Messages**. Write one paragraph, use **Add a detail** to put in
the customer's name or the time, and check the preview. **Use the app's text**
goes back to the original.

One text serves every member, whatever language they use. A detail the member
cannot see is left out of their message.

## Asking an assistant

**Assistant access** in Object Manager (needs `objects.manage`) decides what a
phone's own assistant may find and change. It is off until you turn it on, for
the workspace and then for each object. The assistant works as the member and
never sees more than they do, and the member confirms every change.

This repository holds the part that decides and checks. It does not include a
ready-made connection to a phone's assistant.
