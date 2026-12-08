// Adds a language to the shell's catalogues (ADR 0042 §10), with no code
// change: `pnpm i18n:add-language <tag> [--parent <tag>] [--not-selectable]`.
// See i18n/add-language.ts for what it writes, and docs/i18n/adding-a-language.md
// for the translation and review that follow.
import {addLanguage} from '../i18n/add-language.ts';

const args = process.argv.slice(2);
const tag = args.find(arg => !arg.startsWith('--') && args[args.indexOf(arg) - 1] !== '--parent');
const parentIndex = args.indexOf('--parent');
if (!tag) {
  console.error('Usage: pnpm i18n:add-language <tag> [--parent <tag>] [--not-selectable]');
  process.exit(2);
}
try {
  const added = addLanguage(tag, {
    parent: parentIndex >= 0 ? args[parentIndex + 1] : undefined,
    selectable: !args.includes('--not-selectable'),
  });
  console.log(`Added ${added.tag}, falling back to ${added.parent}${added.overridesOnly ? ', holding only the messages that differ from it' : ''}.`);
  console.log(`Wrote ${added.written.join(', ')} in apps/web/src/locales/.`);
  if (added.untranslated.length) console.log(`${added.untranslated.length} messages are still the English source.`);
  if (added.remaining.length) console.log(`The checks report:\n${added.remaining.map(problem => `- ${problem}`).join('\n')}`);
  console.log('Release builds offer it once it is translated and both reviews are recorded at its hashes (pnpm i18n:hashes).');
} catch (error) {
  console.error(error instanceof Error ? error.message : String(error));
  process.exit(1);
}
