import {cpSync, mkdtempSync, readFileSync, rmSync, writeFileSync} from 'node:fs';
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

  /** A copy of the catalogues whose manifest lists no preview, so release offers reviewed languages only. */
  const withoutPreview = () => {
    dir = mkdtempSync(join(tmpdir(), 'locales-'));
    cpSync(LOCALES_DIR, dir, {recursive: true});
    const manifest = JSON.parse(readFileSync(join(dir, 'catalogues.json'), 'utf8')) as {preview?: string[]};
    delete manifest.preview;
    writeFileSync(join(dir, 'catalogues.json'), JSON.stringify(manifest));
    return `${dir}/`;
  };

  it('builds for release unless development is asked for, whatever the mode', () => {
    const unreviewed = withoutPreview();
    for (const mode of ['production', 'staging', 'development']) {
      const index = run({dir: unreviewed}, {command: 'build', mode}).index();
      expect(exported(index, 'pseudoLocales')).toEqual([]);
      expect(exported(index, 'languages')).toEqual(['en']);
    }
    const development = run({dir: unreviewed, development: true}, {command: 'serve', mode: 'development'}).index();
    expect(exported(development, 'pseudoLocales')).toEqual(['en-XA', 'ar-XB']);
    expect(exported(development, 'languages')).toEqual(['en', 'pt', 'pt-PT']);
  });

  it('records what the build offers, for the release check', () => {
    const release = run({dir: withoutPreview()});
    release.index();
    const [offered] = release.generateBundle();
    expect(offered?.fileName).toBe('i18n-offered.json');
    expect(JSON.parse(offered?.source ?? '')).toEqual({development: false, languages: ['en'], pseudoLocales: [], selectable: ['en'], previews: false});
  });

  it('offers a preview language only in a release build that asks for previews, with what it falls back to, and no pseudo-locale (ADR 0042 §10)', () => {
    const plain = run().index();
    expect(exported(plain, 'languages')).toEqual(['en']);
    expect(exported(plain, 'preview')).toEqual([]);
    const testers = run({previews: true});
    const index = testers.index();
    expect(exported(index, 'languages')).toEqual(['en', 'pt', 'pt-PT']);
    expect(exported(index, 'selectable')).toEqual(['en', 'pt-PT']);
    expect(exported(index, 'preview')).toEqual(['pt-PT']);
    expect(exported(index, 'pseudoLocales')).toEqual([]);
    const [offered] = testers.generateBundle();
    expect(JSON.parse(offered?.source ?? '')).toMatchObject({development: false, previews: true, languages: ['en', 'pt', 'pt-PT']});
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
