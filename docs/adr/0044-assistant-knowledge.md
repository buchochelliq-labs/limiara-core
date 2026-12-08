# 0044: Assistant knowledge from Teialo

## Status

Proposed (2026-12-08). A design decision only: nothing in it is built yet.
Builds on ADR 0034 (the assistant bridge: §2 discovery, §3 operations,
§4 the assistant policy, §7 the OS index), ADR 0042 (languages), ADR 0043
(suggested label translations, for the rule that nothing a machine writes
reaches a member until a person accepts it), ADR 0024 (Limiara on the
device), ADR 0038 (personal data protection) and ADR 0015 (metadata-driven
objects).

It depends on work in [Teialo](https://github.com/buchochelliq-labs/teialo),
an open-source library outside this repository, listed under Consequences.

## Context

The assistant bridge (ADR 0034) lets Siri and Gemini find, read, create
and change records. What it tells them about a workspace comes from
`describe` (ADR 0034 §2): objects, fields, picklist values, quick actions
and timelines, with their labels. That is structure. It says what a
workspace holds, not what it means:

- **Members use their own words.** A member asks for "call-outs" when the
  object is labelled Visit, or for "estimates" when it is labelled Quote.
  A label is one word; a team has several.
- **Workspaces have rules that live nowhere in the metadata.** "A job is
  overdue when its visit date has passed and it is not completed." "Quotes
  expire after 30 days." Members know these; an assistant does not, so it
  guesses or says it cannot help.
- **Answers about meaning should say where they come from.** An assistant
  that repeats a definition should be able to say it is the workspace's
  agreed definition, not its own guess.

The same gap applies to the assistants and agents planned under
"Governed intelligence" in the roadmap: they will need the workspace's
meaning as context, under the same rules.

[Teialo](https://github.com/buchochelliq-labs/teialo) is a lightweight,
provenance-preserving knowledge graph for LLM context, written in Rust.
It merges facts from several sources, keeps for each one its source, its
authority (reviewed by a person, declared by a system that owns it,
observed, inferred, or only proposed) and when it holds, keeps
disagreements between sources visible, marks instruction-like text in
source content, and lets agents propose facts that only a person can
accept. It serves the result as search, context and a short digest, and
renders it as a wiki.

Four constraints from ADR 0034 carry over unchanged:

- **The engine decides access.** Sharing, permissions, field-level
  security and the assistant policy are applied by the engine, not by
  native plugins and not by a library beside them.
- **An assistant is a new way out of the app.** Whatever reaches an
  assistant or the OS index leaves the replica's protection (ADR 0034 §7).
- **Record content is untrusted.** So is any text a person or a plugin
  writes, including definitions.
- **Labels are in the workspace's languages** (ADR 0042).

## Decision

### 1. Teialo holds knowledge about the data, never the data

Teialo is used as a library for the workspace's **knowledge**: what
objects, fields and values mean, what they are also called, and the
workspace's rules. It never holds records, field values, record names,
timelines or anything else that the replica protects. Records stay in the
engine and reach assistants only through the bridge's operations
(ADR 0034 §3), with every check they apply today.

Copying records into the knowledge graph was considered and rejected
(see Alternatives): it would bypass sharing, field-level security, the
assistant policy, the offline lease and the wipe.

### 2. A domain-neutral knowledge crate

A new kernel crate, `platform-knowledge`, wraps Teialo's embeddable API.
It names no business object: everything it holds is fed from metadata,
like the bridge (ADR 0034 §2). It is used by `platform-device` on the
device and can be used by the server for the assistants planned under
"Governed intelligence". It runs in-process with Teialo's in-memory
store, rebuilt from its sources, so it adds no file to protect: what it
holds can always be derived again from the replica's metadata.

### 3. Sources

Facts come from four sources, each with its own authority:

| Source | What it gives | Authority |
| --- | --- | --- |
| Object metadata | Objects, fields, picklist values and quick actions with their labels and help text, from the replica's definitions | declared |
| Workspace glossary | Synonyms, definitions and rules written by an administrator (§6) | reviewed |
| Plugin knowledge | Terms and definitions a plugin ships in its manifest for the objects it owns | declared, by that plugin |
| Help pages | The workspace's or a plugin's help articles, as background | inferred, unless a person reviewed them |

A fact from a plugin carries the plugin as its source, so a plugin's
definition never passes as the workspace's own. When two sources
disagree, the answer shows both (Teialo keeps disagreements visible),
and the workspace glossary is preferred over a plugin's definition.

### 4. Every fact is scoped to what the member may read

Every fact names the objects, fields and values it concerns. Each read
passes the member's access and the assistant policy (ADR 0034 §4), and a
fact about anything the member cannot read, or the policy does not
expose, is left out, together with the relationships that lead to it.
The answer may say that something was withheld, never what.

This keeps one rule for the whole bridge: an assistant learns nothing
through knowledge that it could not learn through `describe`.

### 5. How knowledge reaches assistants

The descriptions of a native plugin's intents and functions are fixed
when the app is built, so the workspace's knowledge cannot be written
into them. It reaches assistants in three ways instead:

- **Matching the member's words.** The bridge's `search` and `list`
  resolve a spoken word through the glossary's synonyms: "call-outs" finds
  Visit records, and "booked" finds the picklist value Scheduled. This is
  done in Rust, in the bridge, so iOS and Android match the same way.
- **A new read operation, `explain`.** Given a term, it returns the
  matching objects, fields or values with their definitions, synonyms and
  rules, each with its source and authority. It is read-only, structured
  like the other operations, left out of the audit like other reads
  (ADR 0034 §3), and returns text as inert data with Teialo's
  instruction-like marker kept.
- **Glossary entries in the OS index.** When indexing is on (ADR 0034
  §7), each glossary term may be indexed as a generic glossary entity, so
  "What counts as overdue?" can be found by meaning. An entry holds the
  term, its synonyms and its definition, never a record. It follows every
  rule of ADR 0034 §7: opt-in, grouped by workspace, expiring with the
  offline lease, cleared on sign-out and wipe, and driven by the bridge's
  index stream.

The assistants planned under "Governed intelligence" receive the
member's scoped digest as context, under their tool grants.

### 6. People decide what the workspace means

The workspace glossary is metadata: versioned, audited and published like
other metadata changes, edited in the Object Manager by administrators who
may change the objects concerned (ADR 0039).

An assistant or a model may **propose** a synonym or a definition, for
example after a member rephrases a request that failed to match. A
proposal is never used until an administrator accepts it, following the
rule of ADR 0043: nothing a machine writes reaches a member until a person
accepts it.

### 7. Languages

Glossary entries are written per language, like labels (ADR 0042).
Synonyms match only in their own language. A read uses the member's
language and falls back as labels do, and the answer says which language
it gives.

## Alternatives considered

- **Help text on objects and fields only.** It holds one description per
  field, with no synonyms, no rules across objects, no relationships and
  no provenance. It remains a source (§3).
- **A glossary store written in the kernel.** It would repeat what Teialo
  already does (provenance, conflicts, proposals, search, scoping) with
  less testing behind it.
- **Records in the knowledge graph.** Rejected (§1): it would bypass the
  engine's checks and the replica's protection.
- **Retrieval over record content with embeddings.** Out of scope here.
  If adopted, it belongs to the assistants of "Governed intelligence",
  under tenant AI policy.

## Consequences

The work is in slices:

1. **Teialo prerequisites**, in that project:
   - an embeddable library API ([teialo#34](https://github.com/buchochelliq-labs/teialo/issues/34));
   - builds for iOS and Android in its CI ([teialo#35](https://github.com/buchochelliq-labs/teialo/issues/35));
   - facts scoped to a reader ([teialo#36](https://github.com/buchochelliq-labs/teialo/issues/36));
   - labels and definitions in several languages ([teialo#37](https://github.com/buchochelliq-labs/teialo/issues/37));
   - the in-memory store, pluggable sources and a domain-neutral core
     ([teialo#4](https://github.com/buchochelliq-labs/teialo/issues/4),
     [teialo#5](https://github.com/buchochelliq-labs/teialo/issues/5),
     [teialo#7](https://github.com/buchochelliq-labs/teialo/issues/7)).
2. **`platform-knowledge`** with the object metadata source and scoping
   (§2 to §4).
3. **The workspace glossary**: metadata, routes, the Object Manager page,
   events and proposals (§6, §7).
4. **The bridge**: synonym matching and the `explain` operation (§5).
5. **Glossary entries in the OS index** on iOS and Android (§5).
6. **Evaluation in the assistant harness**: requests in the members' own
   words, with and without the glossary, and checks that nothing outside
   a member's access is explained.

Until slice 4, assistants behave as ADR 0034 describes.

The platform takes on an external library in a kernel crate. Teialo is
Apache-2.0, like Limiara. It is pinned like other dependencies, and the
crate keeps its interface narrow so that it could be replaced.

## Open questions

- Is the glossary part of the community edition, or an entitlement
  (ADR 0006)?
- Should plugin help pages be indexed in the OS, or only explained on
  request?
- How many glossary entries may a workspace have before the OS index
  needs limits?
