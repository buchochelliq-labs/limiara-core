# Customisation model

How a workspace changes what Limiara and its plugins bring, without code and
without breaking the next upgrade.

## What a workspace may add

- **Its own objects**, with fields, rules, quick actions, automations and
  access.
- **Its own fields** on a plugin's objects, next to the plugin's.
- **Its own choices** in a plugin's picklist, where the plugin allows it.
- **Changes to pages**, published as a layer over the plugin's page
  ([Metadata resolution](metadata-resolution.md)).

What the plugin declared stays the plugin's. A workspace cannot rename or
remove it, so an upgrade never meets a surprise.

## Names keep the two apart

Every object and field has a namespace. Yours start with `custom:`; a plugin's
start with its id:

- `custom:contract`, an object of the workspace;
- `platform.sales:opportunity`, an object of the Sales plugin;
- `custom:region` on `platform.sales:opportunity`, a workspace's field on it.

## Where it is kept

The [object engine](../adr/0015-metadata-driven-objects.md) stores definitions
and records of every object in one set of tables, with index rows for the
fields marked as indexed. A workspace never adds database tables or columns.
Definitions and records both carry the workspace's id and are kept apart by
[row-level security](../adr/0003-postgresql-rls-tenancy.md).

## Contacts before the object engine

Contacts still has tables of its own on servers that have not
[moved to the engine](../operations/migrations.md#moving-contacts-to-the-object-engine).
There, a custom field's name ends in `__c`, as in `service_tier__c`, and its
values sit in a `custom_fields` column of the record. The
[Contacts API](../api/contacts.md) keeps those names after the move.

## Limits

A workspace cannot run its own code, read a plugin's private tables, or change
the database. Automations, rules and formulas are the only logic it can add,
and each is bounded.

This page replaces an earlier decision not to build an object engine, which
[ADR 0015](../adr/0015-metadata-driven-objects.md) reversed.
