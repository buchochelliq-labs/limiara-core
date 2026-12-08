import {readFileSync} from 'node:fs';
import {join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {describe, expect, it} from 'vitest';
import {BASELINE_PATH, type Baseline, type BareString, checkPaths, findBareStrings, ratchetProblems} from './bare-strings';

const root = fileURLToPath(new URL('..', import.meta.url));

describe('no bare strings in JSX (ADR 0042 §3)', () => {
  it('finds none outside the files not yet converted, which only ever hold fewer', () => {
    const baseline = JSON.parse(readFileSync(join(root, BASELINE_PATH), 'utf8')) as Baseline;
    expect(ratchetProblems(checkPaths(root), baseline)).toEqual([]);
  });

  it('refuses a new bare string anywhere, and a baseline the code has outgrown', () => {
    const at = (file: string, line: number): BareString => ({file, line, text: 'Save', kind: 'jsx-text'});
    expect(ratchetProblems([at('src/new/Page.tsx', 3)], {})).toEqual(['src/new/Page.tsx has 1 bare strings, where none are allowed: 3 "Save"']);
    expect(ratchetProblems([at('src/old.tsx', 1), at('src/old.tsx', 2)], {'src/old.tsx': 1})).toEqual(['src/old.tsx has 2 bare strings, more than its 1: 1 "Save"; 2 "Save"']);
    expect(ratchetProblems([at('src/old.tsx', 1)], {'src/old.tsx': 3})).toEqual([`src/old.tsx has 1 bare strings, fewer than its 3: lower it in ${BASELINE_PATH}`]);
    expect(ratchetProblems([], {'src/old.tsx': 3})).toEqual([`src/old.tsx has 0 bare strings, fewer than its 3: lower it in ${BASELINE_PATH}, removing the file`]);
    expect(ratchetProblems([at('src/old.tsx', 1)], {'src/old.tsx': 1})).toEqual([]);
  });

  it('refuses JSX text, visible attributes and rendered literals', () => {
    const found = findBareStrings('Example.tsx', `
      export const A = ({busy}: {busy: boolean}) => <section aria-label="Results">
        <h1>Welcome back</h1>
        <input placeholder={'Search'} title={\`Search \${1}\`} />
        <p>{busy ? 'Saving…' : 'Save'}</p>
        <img alt="A chart" />
      </section>;
    `);
    expect(found.map(item => item.text)).toEqual(['Results', 'Welcome back', 'Search', 'Search', 'Saving…', 'Save', 'A chart']);
  });

  it('allows punctuation, symbols, class names, ids and marked exceptions', () => {
    const found = findBareStrings('Example.tsx', `
      export const A = () => <div className="page header" id="main" data-testid="row">
        <span>{' · '}</span>
        <span>—</span>
        <span>42</span>
        {/* i18n-exempt: a brand mark drawn as text */}
        <b>Limiara</b>
      </div>;
    `);
    expect(found).toEqual([]);
  });
});
