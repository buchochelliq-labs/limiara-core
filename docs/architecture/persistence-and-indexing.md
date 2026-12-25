# Persistence and indexing strategy

## What is used today

| Where | Store | What it holds |
| --- | --- | --- |
| Server | PostgreSQL | Everything: records, definitions, access, audit, events waiting to be sent, sessions |
| Server | NATS JetStream | Events on their way to whoever receives them |
| Device | SQLite, encrypted | One database per workspace |

The same storage tests run against PostgreSQL and SQLite, so the engine behaves
the same on both. A server runs on PostgreSQL only.
[Swappable storage backends](../adr/0013-swappable-storage-backends.md) has the
decision.

## Indexes

- Tables that belong to a workspace have indexes that start with `tenant_id`, so
  one workspace's queries never walk another's rows.
- The object engine keeps index rows for fields marked as indexed. Filters and
  sorts on other fields still work and cost more.
- Search uses its own table of words, in the same database.
- Lists page with a cursor, not with an offset.

## When to add another store

None of these is in use. Each needs evidence first.

- **Object storage**, when files are too large for rows. The interface exists,
  for [photos and signatures](../adr/0055-photos-and-signatures.md).
- **A cache**, when database latency is measured to be the problem.
- **A search engine**, when PostgreSQL's search is no longer enough.
- **An analytics store**, when reports compete with daily work.
- **A graph database**: not for ordinary relationships between records.

A new table for a plugin must say how it will be listed, read and filtered
before its migration is approved.
