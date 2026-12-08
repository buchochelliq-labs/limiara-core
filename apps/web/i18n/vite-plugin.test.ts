import {cpSync, mkdtempSync, rmSync, writeFileSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {afterEach, describe, expect, it} from 'vitest';
import {LOCALES_DIR} from './catalogues';
import {limiaraCatalogues, type CataloguePluginOptions} from './vite-plugin';

type Hook = (this: unknown, ...args: unknown[]) => unknown;

/** Runs the plugin's hooks as Vite would, collecting what it emits, warns and refuses. */
function run(options: CataloguePluginOptions = {}, config = {command: 'build', mode: 'production'}) {
  const plugin = limiaraCatalogues(options);
  const emitted: {fileName: string; source: string}[] = [];
  const warnings: string[] = [];
  const context = {
    addWatchFile: () => undefined,
    emitFile: (file: {fileName: string; source: string}) => { emitted.push(file); return file.fileName; },
    warn: (message: string) => { warnings.push(message); },
    error: (message: string) => { throw new Error(message); },
  };
  const hook = (name: string) => (plugin as unknown as Record<string, Hook>)[name]!;
  hook('configResolved').call(context, config);
  return {
    buildStart: () => hook('buildStart').call(context, {}),
    index: () => String(hook('load').call(context, '\0virtual:limiara-locales')),
    generateBundle: () => { hook('generateBundle').call(context, {}, {}); return emitted; },
    warnings,
  };
}

const exported = (index: string, name: string) => JSON.parse(index.match(new RegExp(`export const ${name} = (.*);`))?.[1] ?? 'null') as unknown;

describe('the catalogue plugin (ADR 0042 §8)', () => {
  let dir: string | undefined;
  afterEach(() => { if (dir) rmSync(dir, {recursive: true, force: true}); dir = undefined; });

  it('builds for release unless development is asked for, whatever the mode', () => {
    for (const mode of ['production', 'staging', 'development']) {
      const index = run({}, {command: 'build', mode}).index();
      expect(exported(index, 'pseudoLocales')).toEqual([]);
      expect(exported(index, 'languages')).toEqual(['en']);
    }
    const development = run({development: true}, {command: 'serve', mode: 'development'}).index();
    expect(exported(development, 'pseudoLocales')).toEqual(['en-XA', 'ar-XB']);
    expect(exported(development, 'languages')).toEqual(['en', 'pt', 'pt-PT']);
  });

  it('records what the build offers, for the release check', () => {
    const release = run();
    release.index();
    const [offered] = release.generateBundle();
    expect(offered?.fileName).toBe('i18n-offered.json');
    expect(JSON.parse(offered?.source ?? '')).toEqual({development: false, languages: ['en'], pseudoLocales: [], selectable: ['en']});
  });

  it('fails a build whose catalogues fail the checks, and warns the development server', () => {
    dir = mkdtempSync(join(tmpdir(), 'locales-'));
    cpSync(LOCALES_DIR, dir, {recursive: true});
    writeFileSync(join(dir, 'pt-PT.json'), JSON.stringify({'common.cancel': 'Cancelar {what}'}));
    expect(() => run({dir: `${dir}/`}).buildStart()).toThrow(/pt-PT: common\.cancel takes \[\{what\}\]/);
    const server = run({dir: `${dir}/`, development: true}, {command: 'serve', mode: 'development'});
    server.buildStart();
    expect(server.warnings.join('\n')).toMatch(/pt-PT: common\.cancel takes/);
  });

  it('fails a build on a catalogue with a repeated key', () => {
    dir = mkdtempSync(join(tmpdir(), 'locales-'));
    cpSync(LOCALES_DIR, dir, {recursive: true});
    writeFileSync(join(dir, 'pt-PT.json'), '{"common.cancel": "Cancelar", "common.cancel": "Anular"}');
    expect(() => run({dir: `${dir}/`}).buildStart()).toThrow(/repeats "common\.cancel"/);
  });
});
