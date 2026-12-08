import {fileURLToPath} from 'node:url';
import {describe, expect, it} from 'vitest';
import {checkPaths, findBareStrings} from './bare-strings';

const root = fileURLToPath(new URL('..', import.meta.url));

describe('no bare strings in JSX (ADR 0042 §3)', () => {
  it('finds none in the converted shell, common components and pages', () => {
    expect(checkPaths(root).map(found => `${found.file}:${found.line} ${found.text}`)).toEqual([]);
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
