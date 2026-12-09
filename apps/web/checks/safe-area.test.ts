import {readFileSync} from 'node:fs';
import {fileURLToPath} from 'node:url';
import {describe, expect, it} from 'vitest';

// The tests in src get CSS imports as empty strings, so these read the
// stylesheets themselves.
const read = (path: string) => readFileSync(fileURLToPath(new URL(`../${path}`, import.meta.url)), 'utf8');

// On an iPhone the app's web view runs under a transparent status bar. The
// page opts into the safe-area insets (index.html's viewport-fit=cover) and
// keeps that strip covered, or content scrolled up shows through it.
describe('the status bar on a phone', () => {
  it('is covered, and sticky bars stop below it', () => {
    const global = read('src/styles/global.css');
    const shell = read('src/shell/app-shell.css');
    expect(read('index.html')).toMatch(/viewport-fit=cover/);
    expect(global).toMatch(/--safe-top: env\(safe-area-inset-top, 0px\)/);
    expect(global).toMatch(/body \{[^}]*padding: var\(--safe-top\)/);
    expect(global).toMatch(/body::before \{[^}]*position: fixed;[^}]*height: var\(--safe-top\);[^}]*background: var\(--surface-canvas\)/);
    expect(shell).toMatch(/\.shell-topbar \{ position: sticky; z-index: 30; top: var\(--safe-top\);/);
    expect(shell).not.toMatch(/position: sticky;[^}]*top: 0;/);
  });
});
