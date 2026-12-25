# 0042: Languages

## Status

Built in part (proposed 2026-12-07): the catalogues and language choice (#371)
the Portuguese screens (#538), and the names a plugin's package gives in
other languages (§13, slice 2, part 1); labels a workspace makes itself are
not translated yet. Builds on ADR 0005 (UI composition and extension
security), ADR 0011 (the shell and its contributions), ADR 0015
(metadata-driven objects), ADR 0019 (the query language, and time zones),
ADR 0024 (Limiara on the device), ADR 0030 (content-free notifications),
ADR 0033 §2 (plugin-declared objects, install and upgrade), ADR 0034 (the
assistant bridge, its fixed sentences and stable codes) and ADR 0038
(personal data protection). It is the platform decision that ADR 0041 §20
(field service internationalisation) relies on, and it decides the first
part of #186. Amends ADR 0034 §10 (§6 below). Delivery slices are in §13.

Decided by the product owner (2026-12-07):

- **More than one language in the first version.** Limiara supports
  several languages in the first version, the one-person offline version
  on the phone (ADR 0041, "The first version is for one person,
  offline"), not later.
- **The phone's language is used.** If the phone's language is
  Portuguese, the app appears in Portuguese: the shell's text, prompts,
  buttons, errors, notifications, and labels such as "Address" and "Job".
- **The member can override it.** A setting offers "System language
  (currently X)" and each shipped language. The default is the system
  language.
- **Portuguese is needed first.** The first customer needs Portuguese,
  and is in Portugal, so European Portuguese (`pt-PT`) is the first
  variant. Brazilian Portuguese (`pt-BR`) stays designed for, as a
  separate catalogue falling back to `pt` (§3), and ships when it has been
  translated and reviewed.
- **An agent translates first.** Catalogues are drafted by an agent and
  checked by a second, independent agent before they ship; a native
  speaker's review follows rather than gating the first release (§8).
- **Anything can be relabelled.** A workspace may rename any label, in
  any language, plugin-shipped labels included. The names underneath, API
  names and table names, stay the same and in English (§4).
- **English and Portuguese ship first.**

Security review (2026-12-07), folded into this proposal:

- Translations are normalised and refuse invisible, bidirectional and
  unassigned characters, and every quoted label is isolated for
  bidirectional text (§4, §9).
- Labels that a member chooses between must stay distinct, after case
  folding and confusable skeletons, in every language (§4).
- Translations are accepted only for shipped languages, in canonical
  form, within a size cap per package; workspace and plugin rows are kept
  apart (§4).
- The server bounds what it reads of `Accept-Language`, never echoes it,
  and never caches by it (§1).
- Reviews are bound to a hash of the reviewed content; security-critical
  messages need a second reviewer and a back-translation (§8).
- ICU `select` and `plural` take only closed or numeric values (§9);
  language chunks come from a fixed map (§3); release builds carry no
  pseudo-locale (§8); a plugin's name and publisher are not translatable
  (§9).

## Context

Every string the platform shows is English today, written inline:

- the web shell's text is in its React components, and dates are
  formatted with a fixed locale in places (`en-GB` in the shell's header
  and in extension-field values);
- object, field and picklist labels, quick actions and validation
  messages are metadata with one label each (ADR 0015, ADR 0033 §2),
  in the language their author wrote;
- the assistant bridge answers with fixed English sentences (ADR 0034
  §10);
- the iOS shell's permission purpose string and its Settings bundle are
  English, and the app declares no localisations;
- problem responses carry a stable `code` and an English `title` and
  `detail`, which the shell shows as they come.

The one exception is the external host for public forms and portals,
which carries its own small English and French copy. It proves the need
but not the approach: its copy is a hand-written table per screen, with no
plural rules, no completeness check and no way for plugins to take part.

ADR 0041 §20 asks every field service slice to be ready for translation
and to format by locale, and says #186 owns the platform work. With
Portuguese needed in the first version, that work cannot wait for the
translation workbench. This ADR decides how the language is chosen, where
strings live, how plugins and workspaces translate their metadata, how
errors and native strings follow, and how translations are kept safe and
correct.

## Decision

### 1. Which language

A **language** is a BCP 47 tag (`en`, `pt`, `pt-PT`, `pt-BR`). It is kept
apart from the **region**, which decides formats (§7), and from the **time
zone** (ADR 0019, #209). Changing one never changes the others.

The shell resolves the language once at start, and again whenever one of
its inputs changes, from the first of these that gives a shipped language:

1. **The member's in-app choice** (§2), if they made one.
2. **The device's preferred languages, in order.** On iOS these are
   `Locale.preferredLanguages`, which already puts iOS's per-app language
   (Settings → Limiara → Language) first when the member set one there.
   iOS offers that per-app setting only to an app that declares its
   localisations, so the app declares every shipped language (§6). The
   native side passes the list to the shell through the bridge; the
   webview's `navigator.languages` is used only where the native side
   cannot answer, and the `ios` workflow checks that the two agree.
3. **On the web,** the browser's `navigator.languages`, which is also what
   it sends as `Accept-Language`.
4. **The workspace's default language** (below).
5. **English.**

Each candidate is **best-matched** with fallback: an exact match first,
then the language's parent following CLDR's parent locales, then the
next candidate. `pt-PT` therefore resolves to `pt-PT`, then `pt`, then the
next preference; `pt-AO` and `pt-MZ` resolve through `pt-PT`, whose CLDR
children they are; a device set to `fr`, then `pt-BR`, gets Brazilian
Portuguese while French is not shipped. Only the first candidate that
matches is used: the shell never mixes languages a screen at a time.
Strings missing from a catalogue fall back along the same chain, ending in
English (§3), which CI makes rare.

**The workspace's default language** is a workspace setting, a shipped
language, changed by an administrator holding a new kernel permission,
`workspace.settings.manage`, and audited. A standalone workspace takes
the device's resolved language when it is created. It is used where no member is present to resolve
for: the language a workspace's own labels are first written in (§4),
messages the server writes for a member it cannot ask (later: emails,
exports run in the background, notifications to others), and the fallback
above.

**On the server,** every request carries the shell's resolved language in
`Accept-Language`, set by the shell rather than left to the browser, so a
member's choice holds there too. The server picks the best shipped match
with the same rules and answers `Content-Language`. API clients that send
no `Accept-Language` get the workspace's default language.

- **Bounded parsing.** The server reads at most the first 256 bytes and
  10 entries of `Accept-Language`, ignores malformed entries and quality
  values, and never echoes the raw header in a response, a log line or an
  error. The device bridge applies the same bounds to the language list
  the native side passes (§1, step 2).
- **Only shipped tags out.** `Content-Language` is always a shipped tag,
  never one copied from the request.
- **Caches.** Anything cached per language (resolved describe responses,
  replica definitions) is keyed by the workspace, its metadata version and
  the resolved shipped tag, never by the raw header. Responses whose
  labels depend on the language carry `Vary: Accept-Language` and
  `Cache-Control: private`.

### 2. The member's choice

- **The setting** is Settings → Language. It lists `System language
  (currently Português (Portugal))`, then each shipped language by its own
  name (`English`, `Português (Portugal)`, `Português (Brasil)`), through
  `Intl.DisplayNames` in that language. The default is the system
  language. Only languages with a complete, reviewed catalogue are listed
  (§8); until `pt-BR` is reviewed, only `Português (Portugal)` is
  offered.
- **Where it is kept.** In the first version the choice is **per device**,
  kept with the app's settings like the server address (ADR 0024), and on
  the web per browser, like other per-browser settings. Later it is also a
  **member preference** that follows the member to other devices. When
  both exist, the device's choice wins, so a shared tablet set to English
  stays English.
- **It applies at once.** Changing it switches the shell's catalogue, the
  labels (§4), formats (§7) and the native strings the app composes (§6)
  without a restart, and re-registers the notification actions. The
  exceptions, which iOS draws itself in iOS's language for the app, are
  listed in §6; the setting says so on iOS and links to the app's page in
  iOS Settings.

### 3. Shell strings

- **Message catalogues.** Every user-visible string in the web shell is a
  message in a catalogue, one file per language
  (`apps/web/src/locales/<language>.json`), keyed by stable, namespaced
  ids (`records.form.save`, `errors.objects.version_conflict`). English
  (`en`) is the source. Portuguese is `pt`, complete, written in European
  Portuguese for Portugal; `pt-PT` and `pt-BR` hold only the
  strings that differ from it (`ficheiro` and `arquivo`, `ecrã` and `tela`). A
  language's catalogue is the merge along its fallback chain, and every
  check (below) runs on the merged result.
- **ICU MessageFormat.** Messages use ICU MessageFormat, with `plural`
  (CLDR rules per language), `select` (including grammatical gender), and
  number and date arguments formatted for the member's locale (§7).
  Messages are whole sentences: no sentence is built by joining
  fragments, and an argument is a value, never a piece of grammar.
- **Bundled, never fetched from elsewhere.** Catalogues are compiled at
  build time and served from the app's own origin (`limiara://` on the
  device, the web app's origin on the web), with the same content
  security policy as the code. Each language is its own chunk, loaded
  lazily when chosen, so a member downloads one language. The chunk is
  picked from a static map of shipped tags to imports, never from an
  import path built from a tag; chunk names carry a content hash; and
  chunks hold catalogue text only, never tenant data. There is no remote
  loading of catalogues or code, and no translation service is called at
  run time.
- **The library: FormatJS (`react-intl`), with messages precompiled.**
  Evaluated against what the platform needs:

  | | FormatJS (`react-intl`) | Lingui | i18next with ICU | First-party wrapper |
  | --- | --- | --- | --- | --- |
  | Licence | MIT | MIT | MIT | ours |
  | ICU MessageFormat | native, the reference JavaScript implementation | native syntax, compiled by its macros | through a plugin over its own format | through a parser we would depend on or write |
  | Runtime size | moderate; smaller with precompiled messages and the parser left out | smallest; messages compiled to functions | largest; core plus the ICU plugin | smallest, until it grows |
  | Typed message ids | yes, by declaring the catalogue's ids to TypeScript | weak; ids default to the English text | yes, by declaring resources | whatever we build |
  | Extraction and checks | `@formatjs/cli` extract, compile and verify | `lingui extract` and `compile` | `i18next-parser` | ours to write |
  | Build integration | none needed at run time | a Babel or SWC macro transform in Vite | none | none |

  FormatJS is chosen because it is standard ICU MessageFormat end to end,
  so translators' tools and the Rust renderer (§6) read the same strings;
  its ids can be typed, so a misspelt key fails `pnpm typecheck`; its
  command-line tool extracts, compiles to an abstract syntax tree and
  verifies catalogues, so the shipped bundle need not carry the
  message parser; and it needs no macro transform in the Vite build. Lingui
  is the close second: smaller, but its macros add a build transform and
  its default ids change whenever the English changes. i18next's ICU
  support is a bolt-on over a different native format, and a first-party
  wrapper would mean owning a MessageFormat parser. Slice 1 records the
  measured bundle cost of the chosen setup in the web build's size budget.
- **Missing keys fall back and fail CI.** At run time a key missing from a
  catalogue falls back along the chain to English, and the development
  build logs it. In CI, `pnpm test` fails when any shipped language lacks
  a key English has, has a key English lacks, has a message that does not
  parse, or uses an argument, plural or select the English message does
  not.
- **No bare strings in JSX.** A first-party check, written with the
  TypeScript compiler API the repository already uses, fails `pnpm test`
  on JSX text and on string literals in user-visible attributes
  (`aria-label`, `title`, `placeholder`, `alt`, `label`) outside the
  catalogues. Values that are not prose (punctuation alone, test ids,
  class names) are allowed, and an exception is marked in the source with
  its reason. Nothing adds a linter for this alone.
- **Plugin web code**, where a plugin ships first-party web components
  (`plugins/*/web`), follows the same rules with its own catalogues under
  its own namespace (§9).

### 4. Plugin and metadata labels

Labels are metadata, not shell strings: a plugin or a workspace owns them,
and they change with metadata versions, not app releases.

- **What is translatable.** Object labels (singular and plural) and name
  labels; field labels and help text; picklist values; statuses and path
  stages (picklist values of a `stage` field); quick actions; dashboard
  cards and apps (ADR 0041); reports; validation rule messages; and
  messages an automation shows a member. Every one of these has one
  translatable text per key and language.
- **Plugins ship translations in their package.** Next to `plugin.toml`, a
  plugin may carry `locales/<language>.toml`, keyed by the manifest's
  stable API names:

  ```toml
  # plugins/sales/locales/pt-PT.toml
  [objects.lead]
  label = "Potencial cliente"
  plural_label = "Potenciais clientes"

  [objects.lead.fields.status]
  label = "Estado"
  options = { new = "Novo", working = "Em contacto", qualified = "Qualificado" }

  [objects.lead.quick_actions.qualify]
  label = "Qualificar"
  ```

  The manifest's own labels are the source language, English for
  first-party plugins, declared as `source_language` in the manifest.
- **The installer validates them** when the plugin is installed or
  upgraded, as it validates the manifest (ADR 0033 §2):
  - **Languages:** only shipped languages and their CLDR parents (`pt`
    for `pt-PT`), each tag in canonical form, with no private-use (`-x-`),
    Unicode (`-u-`) or transformed-content (`-t-`) extensions
    (`plugin.translation_language_not_allowed`).
  - **Keys:** only keys the same version's manifest declares
    (`422 plugin.translation_unknown_key`).
  - **Length:** the same limits as the source label (80 characters for
    labels, as the engine's `LABEL_MAX`, and each property's own limit for
    help text and messages), and a cap on the total size of a package's
    translations (`plugin.translation_too_large`).
  - **Text:** normalised to NFC, then refused if it contains characters
    of the Unicode categories Cc (controls), Cf (format characters, among
    them the bidirectional embeddings and overrides U+202A to U+202E, the
    isolates U+2066 to U+2069, the zero-width characters U+200B to U+200F
    and the byte order mark), Co (private use) or Cn (unassigned), any
    other character Unicode draws as nothing
    (`Default_Ignorable_Code_Point`, among them the variation selectors),
    the blank Braille pattern U+2800, more than two combining marks in a
    row, or leading or trailing whitespace
    (`plugin.translation_invalid_text`).
    Markup and ICU syntax are not interpreted: braces and angle brackets
    are kept as literal characters.
  - **Distinct labels** (below).

  A file that fails is refused with its stable `plugin.translation_*`
  code, and the plugin is not enabled, as for a manifest error. A
  translation missing for a key is allowed; it falls back (below).
- **Workspace metadata.** Workspace-created objects, fields, picklist
  values, quick actions, validation messages and reports get a label per
  shipped language, entered by an administrator who may customise the
  object (ADR 0039's schema duty). In the first version, the Object
  Manager shows every shipped language's label side by side, with the
  workspace's default language first and required, so an administrator
  sees all of them before saving. Workspace translations pass the same
  language, length and text checks as a plugin's
  (`metadata.translation_invalid_text` for the text), and each audit entry
  records the language it changed. The translation
  workbench of #186 (side-by-side editing, filters for what is missing,
  export and import for translators) comes later (slice 5). Translations
  of a plugin's own metadata stay the plugin's, through a new version, as
  relabelling does (ADR 0033 §2).
- **Workspaces may relabel anything.** A workspace may override any
  label in any language, a plugin's shipped translation included (for
  example `Ordem de trabalho` instead of `Trabalho` for job), and its own
  source-language label too. The override is a `workspace` row (above): it
  wins in resolution, survives the plugin's upgrades, and removing it
  brings the plugin's label back. Only labels change. API names, table
  names, event names, error codes and catalogue ids stay the same and in
  English, so queries, formulas, automations, integrations and the
  assistant's requests are unaffected by any relabelling. A relabel passes
  the same checks as any translation (length, text, distinctness), is
  audited and needs the metadata-manage permission.
- **Distinct labels.** Within one object, the labels of its fields, the
  labels of its quick actions, and the labels of one field's picklist
  values must each be distinct in every language, compared after case
  folding and the confusable skeleton of Unicode's UTS #39, so two choices
  a member picks between can never look alike. The check runs on the
  resolved result (workspace, plugin and fallback labels together) when a
  plugin is installed or upgraded and on every workspace edit
  (`plugin.translation_label_conflict`,
  `metadata.translation_label_conflict`).

  One exception, recorded with part 1 of slice 2: a plugin's translation
  may equal a label the workspace gave something of its own, such as its
  own `Morada` field on a visit whose plugin field `Address` becomes
  `Morada`. Refusing the upgrade would stop the plugin for a name nobody
  chose to repeat, so the upgrade goes through and both keep their names.
  Records, queries and automations go by API name and are not affected,
  and an answer by voice is given to neither field but left for the
  member to fill. The Object Manager is to point such a pair out
  (roadmap).
- **Storage.** Translations are kept in `metadata_translations`
  (`tenant_id`, the metadata kind, its target by API name, the key such as
  `label` or `plural_label`, the language, the text, and the source:
  `plugin` with its version, or `workspace`), in both stores, with
  `tenant_id`, a tenant-first index and forced row-level security. The
  unique key is (`tenant_id`, kind, target, key, language, source). Rows
  whose source is `plugin` are written only by the plugin installer, never
  by the Object Manager or the metadata routes; an upgrade replaces the
  previous version's rows, and uninstalling removes them all. Changing one
  is audited, publishes a versioned metadata event and moves the
  workspace's metadata version, like any label change.
- **Resolution.** The engine resolves each label for the request's
  language (§1): the workspace's translation for that language, then the
  plugin's shipped translation, then the same two for the language's
  parents, then the definition's own label in its source language. API
  names never change with the language, so queries (ADR 0019), formulas,
  automations, integrations and the assistant's requests are unaffected.
  Describe responses carry the resolved label; an administrator's
  metadata read can ask for every language.
- **Offline.** The device replica keeps the labels for every shipped
  language and every language the workspace has translations in, carried
  in replica definitions, so switching language works offline and needs
  no sync. Their size is bounded by the length limits.
- **Record data is never translated.** Client names, notes, addresses and
  every other record value are shown as entered, in every language. Search
  and sorting of record values are not changed by this ADR (§12).

### 5. API errors

- **Codes stay; messages come from the code.** Problem responses keep
  their stable `code` and their English `title` and `detail` for API
  clients and logs. The shell renders the message from the code in the
  member's language (`errors.<code>` in its catalogue, with the problem's
  safe arguments, such as a field's label or a limit), and falls back to a
  general message naming the correlation id when it does not know a code.
  A CI check fails when a code the server can return has no message in
  English.
- **Messages that are metadata** (a validation rule's message, a field's
  label in a validation error) are resolved by the server in the request's
  language (§4), so the problem carries them already translated.

### 6. Native strings and the assistant bridge

- **iOS String Catalogs.** The iOS shell's strings are in String Catalogs
  (`.xcstrings`), one entry per string with a value per shipped language:
  the local notifications the app writes (ADR 0041's arrival prompt, its
  "Start job" and "Not now" actions, sync and backup notices), the
  permission purpose strings (`InfoPlist.xcstrings`, such as
  `NSFaceIDUsageDescription` and, with ADR 0041, the location ones), the
  Settings bundle's titles (a `.strings` file per language in
  `Settings.bundle`), and later the Live Activity and widget. The app
  declares its localisations (`CFBundleLocalizations`), which is also what
  makes iOS offer the per-app language (§1).
  *(2026-12-23: as built, the arrival prompt's question and its two
  answers are not in a String Catalog. They are the plugin's texts, per
  language, in its manifest's `[[arrival_prompts]]` (ADR 0041 §13), so
  the shell holds no business words; the shell hands the phone the ones
  in the language the app is in.)*
- **One language for the app.** The native layer uses the language the
  shell resolved, passed down through the bridge when the app starts and
  whenever it changes, not iOS's language on its own, so a notification
  matches the app. It is kept where the widget and Live Activity
  extensions can read it. Push notifications are content-free (ADR 0030)
  and every notification's text is written on the phone, so no server
  needs the member's language for them.
- **What iOS draws itself** follows iOS's language for the app, not an
  in-app choice: permission prompts' purpose strings, the Settings
  bundle, and the app's name. These are translated too, so they are
  right whenever the member chose through iOS (§1, step 2), and the
  in-app setting says the rest of iOS follows Settings → Limiara →
  Language.
- **The assistant bridge (amends ADR 0034 §10).** The bridge's fixed
  sentences become catalogue entries per language
  (`crates/platform-device/locales/<language>.json`, ICU MessageFormat, the
  same rules and checks as §3), embedded in the build. The bridge renders
  them in the app's resolved language with a small first-party renderer
  that supports arguments, `plural` and `select`, using CLDR plural rules
  from ICU4X's `icu_plurals`; the catalogue check refuses any other
  construct in these files. Labels in the sentences are resolved as in §4.
  Codes, the `assistant.v1` contract and the rule that native plugins
  never compose their own messages are unchanged; the reference harness's
  scripts gain a language, and its transcripts are checked in English and
  in Portuguese.
- **Android** uses its string resources and per-app language
  (`LocaleManager`) the same way, later, with the Android shell.

### 7. Formats, right to left

Formats follow ADR 0041 §20, which this ADR adopts for the whole
platform: dates, times, numbers, currencies, durations, distances, plural
rules and collation come from `Intl` (and the platform's own formatters
in native code), never from a fixed locale. The **format locale** joins
the resolved language with the device's region (`pt-PT`, `en-PT`,
`pt-BR`), so a member who reads the app in English in Portugal sees
24-hour times and day-month-year dates; the hour cycle, first day of the
week and measurement system follow the device's own settings where the
platform exposes them. A region chosen in the app, apart from the
device's, comes with the member preference (§2). Right-to-left layout
uses logical properties and `dir` on the document's root, set from the
resolved language. The fixed `en-GB` formats in the shell are replaced in
slice 1.

*(Decided by the product owner, 2026-12-25: in Portuguese, `pt` and
`pt-PT`, the week starts on Monday, where CLDR has Sunday for Portugal.
The language's entry in `catalogues.json` states it as `firstDayOfWeek`,
counted as `Intl` does from 1 for Monday, and it applies whatever region
the device has. An entry's day is not inherited: a regional catalogue,
such as `pt-BR` when it ships, states its own or keeps its region's. In
every other language the region of the format locale decides, from CLDR's
week data, with one exception: Portugal's week starts on Monday, so
English with the region Portugal has Monday and English with the region US
has Sunday. With no region known, the language's likeliest region
decides, which for English is the US. Until the native side hands over
the iPhone's Region, the web view knows only the region in the first
language iOS shows it, which can differ from that setting.
The query
language's `THIS_WEEK`, `LAST_WEEK` and `NEXT_WEEK` start on Monday for
every member, whatever the language.)*

### 8. Translation quality

- **Reviewed before shipping.** A language ships only when its whole
  catalogue, the shell's, the bridge's and the first-party plugins'
  translations, has been reviewed. First, an agent drafts the catalogue
  from the English source and the glossary, and a second agent, working
  independently and without the drafter's notes, reviews every message
  against the source, the glossary and the placeholders, and checks the
  running app at phone and desktop widths for truncation. A native
  speaker of that variant reviews it afterwards (for `pt-PT`, the first
  customer, who uses the app daily), and their corrections are a pull
  request like any other. Nothing ships unreviewed. Each catalogue records
  its reviewer, agent or person, and a hash of the content they
  reviewed. CI compares that hash
  with the catalogue as built, not a date, and a language whose catalogue
  changed since its review is not offered in release builds until it is
  reviewed again.
- **Critical messages.** Messages for confirmations, destructive verbs,
  permission and capability grants, wipe, sign-in and reveal are tagged
  `critical` in the catalogue. A change to one needs a second reviewer
  from `CODEOWNERS`, who checks a back-translation into English against
  the source; the back-translation is made by a third agent that has not
  seen the source.
- **Translators deliver by pull request.** External translators deliver
  catalogues only by pull request, reviewed like code; nothing writes a
  catalogue from a translation tool directly.
- **A glossary** per language fixes the product's words (workspace,
  record, feature, job, visit), so the same thing has the same name
  everywhere.
- **The pseudo-locale.** Development and test builds offer `en-XA`, a
  pseudo-locale made from English with every letter accented and each
  message 30 to 40 per cent longer, bracketed so truncation shows. A
  string that appears unaccented was not externalised. Playwright runs
  the shell's main journeys in `en-XA` at 390 points wide and fails on
  clipped or overflowing text. A right-to-left pseudo-locale, `ar-XB`,
  checks layouts flip. Release builds exclude both, and CI checks the
  built artefact for them.

### 9. Security

- **Translations are data.** Catalogue messages and metadata translations
  render as text nodes, never as HTML or code; nothing uses
  `dangerouslySetInnerHTML` for them. Emphasis or a link inside a shell
  message is a tag placeholder the shell maps to its own components; such
  placeholders are allowed only in the shell's catalogues.
- **Arguments are escaped.** ICU arguments are values, formatted and
  inserted as text; an argument is never parsed as a message, so a record
  value or label containing braces or markup stays literal. A `select`
  takes its value only from a closed set defined in code, and every
  `select` has an `other` branch; a `plural` takes only numbers. Record
  values, and server problem arguments that are not numbers, are only
  ever plain text arguments.
- **Quoted labels are isolated.** The shell wraps every label or value it
  quotes inside a message in `<bdi>`, and the bridge and native code wrap
  it in First Strong Isolate and Pop Directional Isolate (U+2068 and
  U+2069), so right-to-left text in a label cannot reorder the sentence
  around it.
- **Plugins stay in their lane.** A plugin's translations can name only
  its own manifest's keys (§4). They cannot replace kernel or shell
  strings, another plugin's keys or a workspace's translations, and a
  plugin with first-party web code has its catalogues under its own
  namespace. A plugin's name and publisher are not translatable, so the
  grant prompts of ADR 0040 always name the plugin as it was registered.
- **Security-critical text comes only from first-party catalogues.**
  Confirmations (ADR 0034 §5 and every two-step write), permission and
  capability prompts (ADR 0040), sign-in, wipe and owner checks, and the
  reveal prompts of ADR 0038 take their wording only from first-party
  catalogues bundled with the app: the shell's, the bridge's and the iOS
  String Catalogs (§6). They may quote a label as an argument, as data, but a
  translation cannot change what such a prompt asks, so a malicious or
  careless translation cannot make "Delete" read "Cancel".
- **Length caps** on every translation (§4) keep a translation from
  pushing a prompt's own text off screen.
- **No remote content.** Catalogues come from the build or the plugin
  package that passed the installer, never from a URL (§3).

### 10. Shipped languages

English (`en`) and Portuguese (`pt`, with `pt-PT` and `pt-BR`) ship first.
More languages follow with the workbench (#186), in an order the product
owner decides. Adding a language is a catalogue for the shell, the bridge
and the iOS strings, translations for the first-party plugins, a glossary
and a review, with no code change.

The shell's catalogues hold to that with nothing written per language:

- the fallback chain (§1) follows CLDR's parent locales, generated from a
  pinned CLDR release, and a script other than the language's likely one
  falls back to the root, so `zh-TW` never shows Simplified Chinese and
  `sr-Latn` never shows Cyrillic;
- the text direction (§7) comes from the script;
- the script allowlist (§4 "Text") follows the script the tag names or
  implies, letters from the script itself and not from characters it only
  shares, with at most two combining marks in a row; languages in a script
  other than Latin may also use Latin letters, for names and
  abbreviations, but never inside one of their own words;
- every `plural` must have each form its language needs for whole
  counts, from CLDR's plural rules;
- each glossary (§8) has the same shape, checked with the catalogues;
- `pnpm i18n:add-language <tag>` writes a language's catalogue, glossary
  and pending reviews at a placeholder hash, and never makes a variant in
  another script fall back to its language ([Adding a language](../contributing/adding-a-language.md)).

**Previews.** A language can ship to testers before its review is
recorded: `catalogues.json` lists it under `preview`, and a release build
that asks for previews (`LIMIARA_PREVIEW_LANGUAGES=1`) offers it, with the
catalogues it falls back along. Only a manual run of the TestFlight
workflow asks; every other release build, an `ios-v*` tag's App Store
candidate included, offers reviewed languages only, and the release check
refuses a preview in a build that did not ask. Settings → Language marks a
preview as one, as in `Português (Portugal) (preview)`. A preview must be
a language a member can choose. It never lets in a pseudo-locale or a
development build, and it changes no review record: the review is still
owed, and its hashes still bind it, because its security-critical
messages (§8) have not had their second review yet. A language comes off
`preview` once its review is recorded. A build from a manual run must not
be submitted to the App Store. `pt-PT` is a preview from December 2026.

The bridge's catalogues, the iOS String Catalogs, plugin translations and
API error messages are keyed by the same tags, with the same fallback and
reviews, as their slices land.

### 11. Where each language comes from, in short

| What | Written by | Resolved | Offline |
| --- | --- | --- | --- |
| Shell text, errors, prompts | the shell's catalogues | in the shell | bundled |
| Bridge sentences | the bridge's catalogues | in `platform-device` | bundled |
| Notifications, iOS strings | String Catalogs | on the phone | bundled |
| Plugin labels | `locales/<language>.toml` | by the engine | in the replica |
| Workspace labels | administrators | by the engine | in the replica |
| Record data | members | never translated | in the replica |

### 12. Not decided here

Locale-aware sorting and search of record values (collation on both
stores, and search keys under ADR 0013) and a member's own region and
time zone settings stay with #186 and #209; this ADR changes only how
the shell sorts what it already holds, through `Intl.Collator`.

### 13. Slices

1. **The shell's foundation.** FormatJS with precompiled catalogues and
   typed ids; resolution (§1) on the device and the web, with the native
   language list over the bridge; Settings → Language on both, applying at
   once; `Accept-Language` from the shell and `Content-Language` from the
   server; the workspace default language; the pseudo-locales; the
   catalogue and bare-string checks in CI; every existing shell string
   extracted into English and translated into Portuguese; the fixed
   formats replaced (§7).
2. **Metadata label translations.** `locales/<language>.toml` and
   `source_language` in manifests; the installer's checks and codes;
   `metadata_translations` in both stores with forced row-level security;
   resolution in the engine; translations in replica definitions; per
   language labels in the Object Manager; Field Service, Sales, Contacts
   and Activities ship Portuguese.

   *(2026-12-25: part 1 is built: everything a plugin's package names,
   on a server and on a phone, with Portuguese for the first-party
   plugins. The rest of the slice is in
   [the roadmap](../roadmap/README.md). What building it decided:*
   - *A manifest is English: `source_language` is written down and must
     name a shipped language. A locale file that cannot be read as one is
     `plugin.translation_invalid_file`. The checks run when a package is
     read and again in the installer. The look-alike check covers Latin
     letters, and a label with letters of another script is refused until
     a language that uses one ships.*
   - *Each row of `metadata_translations` also keeps the label it
     translates, and applies only while the definition still carries it.
     A plugin's report the workspace renamed, or its copy of a related
     action, therefore shows the workspace's words in every language.*
   - *Texts the engine keeps no definition of (apps, cards, guided
     creates, theme descriptions, a plugin's own navigation and field
     zones) are resolved from the manifest and not copied to the table.*
   - *Labels are resolved in the store's transaction and kept no longer,
     so nothing cached can mix languages. A change to a definition always
     reads and writes the source labels: a form shown in Portuguese that
     sends a Portuguese label back unchanged leaves the source as it was.*
   - *Rows change with the package, whatever its version. A phone brings
     its carried plugins in line on every open, so a workspace gets new
     translations with the app even when the plugin's version is the
     same. A server installs when a plugin is enabled, so there a new
     translation needs a new version of the plugin.*
   - *Without `Accept-Language`, or with none of its languages shipped,
     labels are in their source language and `Content-Language` is `en`,
     until the workspace default language exists (§1).*
   - *A synced device takes the translations its app carries for the
     first-party plugins, under the same rule, so it switches language
     offline. Those of other plugins wait for the replica definitions.*
   - *The labels of fields a plugin adds to another plugin's object have no
     key in a locale file yet: they are shown in the source language.*
   - *The assistant bridge stays in the source language until slice 3.)*
3. **Native iOS.** String Catalogs, the permission purpose strings, the
   Settings bundle, notifications in the resolved language, the declared
   localisations and iOS's per-app language; the bridge's catalogues and
   renderer (§6).
4. **API error messages by code.** `errors.<code>` for every code the
   server returns, the check that none is missing, and the general
   fallback.
5. **The translation workbench and more languages** (#186): side-by-side
   translation of all metadata, export and import for translators, the
   member preference that follows the member, a region setting, and the
   next languages.

Slices 1 to 4 are part of the first version and come before the field
service slices that add strings, so those slices are written in both
languages from the start (ADR 0041 §19).

Each slice:

- runs on the web and in the device shell over the replica, and on both
  stores where it touches metadata;
- keeps forced row-level security, `tenant_id` and tenant-first indexes on
  every new tenant-scoped table;
- audits every administrative change and publishes versioned events;
- has Playwright journeys in English, Portuguese and `en-XA`, at desktop
  width and at 390 points wide;
- records any validation it cannot run here, with the command and what
  blocked it.

## Alternatives considered

- **English only in the first version, languages later.** Rejected by the
  product owner: the first customer needs Portuguese, and retrofitting
  strings across shipped slices costs more than writing them once.
- **The device's language only, no in-app choice.** Simplest, and iOS's
  per-app language covers much of it. Rejected: the product owner wants
  the choice inside the app, and the web has no equivalent.
- **Translating labels on the client** from a catalogue keyed by API
  name. Rejected: labels are metadata that plugins and workspaces own and
  version, the server needs them for validation errors and exports, and
  the replica already carries metadata.
- **One Portuguese catalogue.** Rejected: European and Brazilian
  Portuguese differ in everyday interface words and forms of address, and
  a Brazilian customer would see Portugal's words.
- **Waiting for a native speaker before the first release.** Rejected
  for the first version: it would hold the first customer back, and an
  agent's draft checked by an independent agent, with the customer's own
  corrections following, reaches them sooner. Critical messages keep a
  person in the loop through `CODEOWNERS`.
- **Loading catalogues from a translation service at run time.**
  Rejected: it fetches content into the authenticated origin from
  elsewhere, fails offline and makes a shipped build's text change without
  review.
- **Plugin translations with ICU placeholders.** Rejected for now:
  metadata texts are short and fixed, and plain text cannot carry syntax
  a translator or plugin could abuse.
- **Machine translation shipped directly.** Rejected: errors in prompts
  and confirmations are a safety problem, not a style one.
  Suggestions that an administrator reads and accepts, for a workspace's
  own labels only, are ADR 0043.

## Consequences

- Every user-visible string goes through a catalogue, and CI refuses
  strings that do not; new work costs a catalogue entry and a Portuguese
  translation, which reviewers check like code.
- The web bundle gains the FormatJS runtime and one catalogue chunk per
  language; the measured cost goes into the size budget.
- A new kernel permission, `workspace.settings.manage`, for the
  workspace's default language.
- Metadata gains `metadata_translations`, manifests gain locale files, and
  replica definitions grow by the translations they carry.
- Problem responses are unchanged for API clients; the shell stops showing
  their English text.
- The assistant bridge speaks the member's language; ADR 0034 §10 is
  amended accordingly.
- On iOS, an in-app language choice does not reach the strings iOS draws
  itself; the setting explains this and links to iOS Settings.
- A language cannot ship without a review, by an agent at first and a
  native speaker after, and a changed catalogue loses its review until it
  is reviewed again.
- Relabelling can make two workspaces call the same thing by different
  names; support and documentation refer to the API name, which never
  changes.

## Open questions

- **The assistant's language.** Should bridge answers follow the system
  assistant's own language, when it differs from the app's, rather than
  the app's?
- **Following the member.** When the member preference arrives (slice
  5), should a device without its own choice follow it, or keep following
  the device's language?
- **The next languages** after English and Portuguese, and their order.
