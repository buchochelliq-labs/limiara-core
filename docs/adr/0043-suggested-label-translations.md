# 0043: Suggested label translations

## Status

Proposed (2026-12-08). A design decision only: nothing in it is built in
the first version, and it is delivered in a later release. Builds on
ADR 0042 (languages, and its §4 on plugin and metadata labels), ADR 0039
(object administration), ADR 0040 (plugin capability grants), ADR 0038
(personal data protection) and ADR 0006 (entitlements and the open-core
boundary). It narrows ADR 0042's rejection of machine translation (its
"Alternatives considered") without reversing it: nothing a machine writes
reaches a member until a person accepts it.

Decided by the product owner (2026-12-08):

- **Considered now, built later.** Suggesting translations is part of the
  architecture now, so the label work of ADR 0042 leaves room for it, and
  it ships in a later release.
- **Its own decision.** It is recorded here, apart from ADR 0042.

Security review (2026-12-08), folded into this proposal:

- A service-plugin provider waits for ADR 0040's outbound grants to be
  enforced, and being a provider is its own capability, which grants
  nothing else (§3).
- What a request carries is limited to the object being edited; free
  text goes off the device only by a separate choice; every request that
  leaves the device is audited (§3, §4).
- Choices a member makes (picklist values, statuses, quick actions) are
  shown with a back-translation, and a suggestion that mixes scripts or
  adds a link, address or number is not shown (§1, §4).
- Only a model that runs on the device counts as on the device (§3).
- Limits per member, per workspace and per provider, with stated caps
  (§4); the audit records the provider, the suggestion and whether it
  was edited (§1).

## Context

ADR 0042 §4 gives every workspace label one text per shipped language:
object labels, field labels and help text, picklist values, statuses,
quick actions, dashboard cards and apps, reports, and validation and
automation messages. A plugin ships translations of its own labels in its
package, drafted and reviewed like the shell's catalogues (ADR 0042 §8).
The workspace's own labels, and its relabelling of a plugin's, are typed
by an administrator, in every shipped language, in the Object Manager.

A workspace with several languages has many such labels, and an
administrator who adds a field types its label once for each language.
Most administrators are not translators. Translation tools and language
models are good at short labels, and the phone may carry a language model
of its own that works offline. They also make mistakes, and a label is
what a member reads before choosing.

## Decision

### 1. Suggestions, never translations

- **A suggestion is a proposal in a form.** Where an administrator edits
  labels per language (the Object Manager of ADR 0042 §4, and the
  translation workbench of its slice 5), a **Suggest** action fills in
  the languages that have no label yet with suggested text. Suggestions
  are form state: shown in the editor, marked as suggestions, and stored
  nowhere.
- **A person accepts each one.** A suggestion becomes a translation only
  when an administrator who may customise the object (ADR 0039's schema
  duty, and the metadata-manage permission of ADR 0042 §4) saves it,
  after it has been shown to them. An administrator may edit a suggestion
  before saving it, or discard it. Nothing saves a suggestion by itself:
  not on a schedule, not when a language is added, not when the source
  label changes.
- **An accepted suggestion is a workspace translation.** It is stored as
  a `workspace` row of `metadata_translations` (ADR 0042 §4), passes the
  same language, length, text and distinct-label checks, publishes the
  same metadata event and moves the metadata version, exactly as typed
  text does. Its audit entry also records that it began as a suggestion,
  the provider and its version, a hash of the suggested text and whether
  the administrator edited it before saving, so a workspace can list the
  labels that came from suggestions, and those saved unedited. A
  provider on the server issues a suggestion id that the save quotes, so
  the server knows the suggestion was its own; a suggestion made on a
  device is recorded as the device asserted it.
- **Choices are shown with their meaning.** For picklist values,
  statuses, path stages and quick actions, the labels a member chooses
  between, the editor shows the source label beside each suggestion and
  a back-translation of the suggestion into the source language, made
  by a separate request. An administrator who does not read the target
  language can still see that "Do not contact" did not become "Contact".
- **A changed source label is not re-translated.** When an English label
  changes, its other languages keep their text, and the editor shows them
  as possibly out of date, with Suggest available again.

### 2. What can be suggested

- **Only labels a workspace owns.** The metadata texts of ADR 0042 §4
  that a workspace writes: its own objects, fields, picklist values,
  statuses, quick actions, dashboard cards, apps, reports and messages,
  and its relabelling of a plugin's labels.
- **Never the platform's own text.** The shell's catalogues, the
  bridge's sentences, the iOS strings and every security-critical message
  (confirmations, permission and capability prompts, sign-in, wipe,
  reveal; ADR 0042 §9) come only from first-party catalogues reviewed as
  ADR 0042 §8 says. No suggestion from this interface reaches them. (The
  agents that draft those catalogues work under ADR 0042 §8's reviews, not
  through this interface.)
- **Never record data.** Record values are never translated (ADR 0042
  §4), so they are never sent to a provider, and nothing a provider sees
  comes from a record.
- **Not a plugin's shipped translations.** A plugin's own labels are
  translated in its package, by its publisher, before it is installed.
  A publisher may draft them with any tool; the installer checks them as
  ADR 0042 §4 says, whatever wrote them.

### 3. Providers

- **One narrow interface in the kernel.** The kernel defines a
  domain-neutral translation suggestion interface. A request carries the
  source language and the target language, and a list of entries, each
  with its key, its source text and its kind (object label, field label,
  picklist value, and so on), and the label of the object it belongs to
  as context. It also carries the language's glossary (ADR 0042 §8) and
  the workspace's relabelling of the object being edited, so a workspace
  that calls a job `Ordem de trabalho` gets suggestions that agree with
  it; never the labels of objects the administrator may not customise.
  A response is a text per key. A provider receives nothing else through
  this interface: no database access, no record, no member's identity,
  no credentials. Requests are built inside the workspace's tenant
  context, and a provider keeps no state, cache or glossary from one
  workspace to the next.
- **Providers are pluggable.** A provider can be:
  - **on the device**, using a language model that runs on the device,
    so suggestions work offline and nothing leaves the phone. A model the
    operating system may run elsewhere, on its vendor's servers, is an
    off-device provider and is disclosed as one;
  - **a service plugin** that calls a translation service, as any plugin
    runs: its outbound host declared in its manifest and granted per
    workspace (ADR 0040), and nothing reached beyond it. Such a provider
    can be chosen only once ADR 0040's outbound grants are enforced (its
    follow-up); until then the on-device provider is the only one;
  - **none**, the default: Suggest is not shown.
- **Being a provider is its own capability.** A plugin is a provider
  only through a `translation_suggest` capability, granted per workspace
  like any other (ADR 0040). It gives the plugin nothing else, and a
  plugin holding other grants (events, data, storage) cannot be chosen as
  the provider, so labels never meet anything else it can reach.
- **The workspace chooses.** An administrator turns suggestions on for
  the workspace and picks its provider, an audited setting. Choosing a
  provider that sends labels off the device is a decision about where
  data goes, so it needs the plugin grant permission of ADR 0040, and
  the choice says so and names where they go. Asking for suggestions
  needs the same duty as editing that object's labels (§1).
- **Free text goes off the device only by choice.** Help text and
  validation and automation messages are text an administrator types, and
  can hold names or numbers (ADR 0038). They are sent to an off-device
  provider only if the workspace also turned that on for them, apart from
  short labels.
- **Availability is not authorisation.** Whether a provider is available
  in a deployment may be an entitlement (ADR 0006). Who may ask for
  suggestions and who may accept them is a permission, decided as above,
  whatever the entitlement says.

### 4. Security

- **A suggestion is untrusted text.** It is normalised and checked like
  any translation (ADR 0042 §4): NFC, no controls, format, private-use or
  unassigned characters, the length limit of the label it fills, and the
  distinct-label check against the object's other labels in that
  language. It is also refused if it mixes scripts against the target
  language's own (Unicode's UTS #39 restriction levels), or holds a link,
  an email address or a number that its source does not. A suggestion
  that fails is not shown; the editor says that no suggestion is
  available for that label.
- **No syntax is interpreted.** Suggestions are plain text, rendered as
  text: braces and angle brackets stay literal, as for every label.
- **Labels are data, not instructions.** A label's source text is sent to
  a provider as data. A label written to steer a provider can at worst
  produce a wrong suggestion. It is refused by the checks above or shown
  to a person, with a back-translation where a member chooses between
  labels, before anything is saved; and the workbench lists suggestions
  saved unedited, so a later reviewer can find them.
- **What leaves the device is bounded.** A request carries only the
  entries the administrator asked to fill, at most 200 entries and 64 KiB
  per request. Requests are limited per member and per workspace, and
  each provider has a daily budget per deployment; a batch for a whole
  language (an open question below) counts against the same limits.
  Labels can say
  something about a business (the names of its objects and statuses), so
  no label leaves a device or a server unless the workspace chose a
  provider that sends them.
- **Every request that leaves the device is audited**: who asked, the
  provider and its host, the number of entries and their keys, never
  their text.
- **The audit shows the origin.** Every saved translation that began as a
  suggestion is audited with its provider, so a wrong label can be traced
  to how it was made.

### 5. What ADR 0042's label work keeps room for now

Nothing here is built in the first version. So that it can be added
without changing the label work of ADR 0042, that work:

- keeps per-language label editing as form state that is saved as one
  audited change per object and language, so accepting several
  suggestions is one save;
- keeps the audit entry of a translation open to recording its origin
  (typed, suggested, imported) and the provider's details (§1);
- marks a label in another language as possibly out of date when its
  source label changes, and keeps the text it has;
- keeps the glossary and the workspace's relabelling readable as data, so
  a provider can be given them;
- gives no plugin or provider access to `metadata_translations` other
  than through the metadata routes, which an administrator calls.

## Alternatives considered

- **Translating on save, automatically.** Rejected: a label a member
  chooses between would reach them without anyone reading it, which
  ADR 0042 rejects for good reason.
- **Translating at read time.** Rejected: a member would see text that no
  one saved, it changes when the provider changes, it cannot be audited
  and it fails offline.
- **Suggesting the platform's own strings in the app.** Rejected:
  security-critical text comes only from reviewed first-party catalogues
  (ADR 0042 §9).
- **Export and import for translators only.** Kept, in ADR 0042's slice
  5, and not replaced: a workspace with a translator uses that;
  suggestions are for one without.
- **A single built-in translation service.** Rejected: it would tie the
  core to one vendor, send labels off the device by default and fail
  offline.

## Consequences

- The kernel gains, when this is built, a translation suggestion
  interface and a workspace setting for its provider; each provider is
  reviewed as a capability like any other.
- Administrators can fill in a new language's labels much faster, and
  still read every one before it is saved.
- The audit can tell typed, suggested and imported translations apart.
- The label work of ADR 0042 carries the small constraints of §5 from its
  first slice.

## Open questions

- **Which provider first**: the phone's own language model, for the
  one-person offline version, or a service plugin for workspaces on the
  server.
- **A whole language at once.** When a workspace adds a language, should
  the workbench offer to suggest every missing label in one batch, each
  still accepted by a person, or one object at a time?
- **Quality.** How suggestions are measured against reviewed
  translations, and whether a workspace sees how often they were edited
  before saving.
