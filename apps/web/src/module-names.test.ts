import {readdirSync} from 'node:fs';
import {dirname, join, relative} from 'node:path';
import {fileURLToPath} from 'node:url';
import {describe, expect, it} from 'vitest';

const root = dirname(fileURLToPath(import.meta.url));
const moduleFile = /\.(ts|tsx)$/;

function modules(dir: string): string[] {
  return readdirSync(dir, {withFileTypes: true}).flatMap(entry => {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) return modules(path);
    return moduleFile.test(entry.name) ? [relative(root, path)] : [];
  });
}

describe('module names', () => {
  // macOS and Windows file systems ignore case, so `./TabBar` could open
  // `tabBar.ts` there: the iOS build runs on macOS and broke this way.
  it('never differ only in case', () => {
    const byName = new Map<string, string[]>();
    for (const file of modules(root)) {
      const key = file.replace(moduleFile, '').toLowerCase();
      byName.set(key, [...(byName.get(key) ?? []), file]);
    }
    expect([...byName.values()].filter(files => files.length > 1)).toEqual([]);
  });
});
