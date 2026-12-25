# Adding a language

Limiara's web app is translated through message catalogues, as
[ADR 0042](../adr/0042-languages.md) describes. Adding a language takes its
catalogue, its glossary and two reviews, with no code change. This page
covers the web app's catalogues; the device's strings, plugin labels and
API error messages follow the same model as their slices land (see the
[roadmap](../roadmap/README.md)).

## 1. Create the files

From the repository root:

```sh
pnpm --filter web i18n:add-language de
```

The tag is a BCP 47 tag in canonical form, with only a language, a script
and a region: `de`, `pl`, `ja`, `sr-Latn`, `es-419`, `pt-BR`. The command
writes, in `apps/web/src/locales/`:

- **A language** (`de`): `de.json`, a full catalogue seeded with the
  English source for the translator to replace, and `glossary/de.json`,
  with the product's words to translate.
- **A regional variant** of a language that already has a catalogue
  (`pt-BR` over `pt`, `es-419` over `es`): an empty catalogue that holds
  only the messages that differ from its parent, sharing its language's
  glossary. `--parent <tag>` chooses another parent. A variant in another
  script than its language (`sr-Latn` beside Cyrillic `sr`, `zh-Hant`
  beside Simplified `zh`) is a language of its own, with a full catalogue
  and its own glossary, and never falls back to the other script.
- An entry in `catalogues.json`, falling back along its parent to English,
  listed in Settings → Language (unless `--not-selectable`), with both
  reviews pending at a placeholder hash, so a reviewer records the hashes
  of what they reviewed. The calendar's week starts on the first day of the
  member's locale; where that is decided for the language instead, add
  `firstDayOfWeek`, from 1 for Monday to 7 for Sunday (ADR 0042 §7).

It then prints what the checks still report. A release build offers the
language only once it is translated and reviewed; until then, development
builds and tests offer it, so it can be tried in the running app.

## 2. Translate

ADR 0042 §8 sets the process: an agent drafts the catalogue from the
English source and the glossary, and a second agent, working
independently, reviews every message. The catalogue checks, run by
`pnpm test` and before every build, refuse:

- an id the English source lacks, or, in a full catalogue, one it has
  that is missing;
- a message that does not parse as ICU MessageFormat, or takes other
  arguments, tags or `select` values than its source;
- a `plural` without a form the language needs for whole counts: Polish
  needs `few` and `many`, Arabic `zero`, `two`, `few` and `many`; the
  check names each missing form with a count that takes it;
- letters outside the language's script, taken from its tag (Latin for
  `de`, Cyrillic for `sr`, Han and kana for `ja`), more than two combining
  marks in a row, and full-width Latin letters; languages in another
  script may also use Latin letters, for names and abbreviations, but not
  inside a word of their own script, where a Latin letter could pass for
  one of theirs;
- control, format, private-use or unassigned characters, text not in NFC,
  and a message much longer than its source;
- a glossary without its variant, how it addresses the member, or a
  translation for each word.

The language's fallback follows CLDR's parent locales, generated from the
pinned `cldr-core` package (`pnpm --filter web i18n:cldr-parents`), and
never crosses scripts: `zh-TW` does not fall back to Simplified `zh`. The
text direction comes from the script, so a right-to-left language lays
out right to left with no code change.

## 3. Review and ship

Reviews are bound to hashes of the content reviewed, never to a date.
`pnpm --filter web i18n:hashes` prints each catalogue's `contentHash` and
`criticalHash`. The review record in `catalogues.json` takes:

- `reviewer`: `independent agent review`, or a catalogue owner from
  `.github/CODEOWNERS`, at the `contentHash` they reviewed;
- `criticalReviewer`: a catalogue owner, who checks a back-translation of
  the critical messages (confirmations, destructive verbs, grants,
  sign-in, wipe and reveal), at the `criticalHash` they reviewed.

A release build offers the language once both match the catalogue as
built. Any later change to the English source or to a catalogue on its
chain makes the hashes differ, and the language waits for a new review.
