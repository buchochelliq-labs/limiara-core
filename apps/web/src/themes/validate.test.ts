import {describe, expect, it} from 'vitest';
import original from '../../../../crates/plugin-contract/fixtures/themes/original.json';
import shared from '../../../../crates/plugin-contract/fixtures/themes/cases.json';
import {validateTheme} from './validate';

// The same cases the Rust validator runs (plugin-contract's themes module),
// so the server and the shell refuse the same themes for the same reason.

type Case = {case: string; set?: Record<string, unknown>; remove?: string[]; expect: 'ok' | {reason: string; field: string}};

function patched(entry: Case): Record<string, unknown> {
  const theme = structuredClone(original) as Record<string, unknown>;
  for (const [path, value] of Object.entries(entry.set ?? {})) {
    const [head = '', key] = path.split('.');
    if (key === undefined) theme[head] = value;
    else (theme[head] as Record<string, unknown>)[key] = value;
  }
  for (const path of entry.remove ?? []) {
    const [head = '', key = ''] = path.split('.');
    delete (theme[head] as Record<string, unknown>)[key];
  }
  return theme;
}

describe('the theme validator', () => {
  const cases = (shared as {cases: Case[]}).cases;

  it('runs the whole shared table', () => {
    expect(cases.length).toBeGreaterThanOrEqual(40);
  });

  for (const entry of cases) {
    it(entry.case, () => {
      const issue = validateTheme(patched(entry));
      const got = issue ? `${issue.reason}:${issue.field}` : 'ok';
      const want = entry.expect === 'ok' ? 'ok' : `${entry.expect.reason}:${entry.expect.field}`;
      expect(got).toBe(want);
    });
  }

  it('gives a contrast failure its ratio', () => {
    const theme = patched({case: 'border', set: {'light.line_strong': '#bac1c7'}, expect: 'ok'});
    expect(validateTheme(theme)?.ratio).toBeCloseTo(1.82, 2);
  });

  // The shell reads themes from the network, so anything not shaped like a
  // theme is refused rather than read.
  it.each([
    ['nothing', null, 'malformed:theme'],
    ['a list', [], 'malformed:theme'],
    ['a theme with a stylesheet', {...original, css: 'body { display: none }'}, 'malformed:css'],
    ['roles that are not a map', {...original, light: ['#ffffff']}, 'malformed:light'],
    ['a colour that is a number', {...original, light: {...original.light, canvas: 16777215}}, 'invalid_colour:light.canvas'],
    ['a weight that is text', {...original, type: {...original.type, display_weight: '800'}}, 'malformed:type.display_weight'],
  ])('refuses %s', (_name, value, want) => {
    const issue = validateTheme(value);
    expect(issue ? `${issue.reason}:${issue.field}` : 'ok').toBe(want);
  });
});
