import {describe, expect, it} from 'vitest';
import {MAX_OFFERED_THEMES, themesFromApi} from './contributions';
import {ORIGINAL} from './original';

const offered = (id: string, changes: Record<string, unknown> = {}) => ({...ORIGINAL, id, plugin: id.split(':')[0], ...changes});

describe('the themes a workspace offers, as the contributions carry them (ADR 0047 §8)', () => {
  it('reads the default and each theme that passes the validator', () => {
    const themes = themesFromApi({default: 'original', offered: [offered('platform.themes:tuga', {name: 'tuga', label: 'Tuga'})]});
    expect(themes.default).toBe('original');
    expect(themes.offered.map(theme => [theme.id, theme.plugin, theme.label])).toEqual([['platform.themes:tuga', 'platform.themes', 'Tuga']]);
  });

  it('leaves out a theme that fails, one of the wrong shape, and a second with the same id', () => {
    const faint = offered('platform.themes:faint', {name: 'faint', light: {...ORIGINAL.light, line_strong: '#bac1c7'}});
    const styled = {...offered('platform.themes:styled', {name: 'styled'}), css: 'body { display: none }'};
    const twice = offered('platform.themes:tuga', {name: 'tuga'});
    const themes = themesFromApi({default: 'original', offered: [twice, faint, styled, 'tuga', twice]});
    expect(themes.offered.map(theme => theme.id)).toEqual(['platform.themes:tuga']);
  });

  it('refuses an id that does not name the plugin and the theme', () => {
    const themes = themesFromApi({default: 'original', offered: [offered('tuga'), offered('platform.themes:other', {name: 'tuga'}), offered('javascript:alert(1)', {name: 'alert'})]});
    expect(themes.offered).toEqual([]);
  });

  it('falls back to Original when the block is missing or its default is not offered', () => {
    expect(themesFromApi(undefined)).toEqual({default: 'original', offered: []});
    expect(themesFromApi({default: 'example.gone:theme', offered: []}).default).toBe('original');
    const kept = themesFromApi({default: 'platform.themes:tuga', offered: [offered('platform.themes:tuga', {name: 'tuga'})]});
    expect(kept.default).toBe('platform.themes:tuga');
  });

  it('reads at most a bounded number of themes', () => {
    const many = Array.from({length: MAX_OFFERED_THEMES + 5}, (_, index) => offered(`example.p${index}:theme`, {name: 'theme'}));
    expect(themesFromApi({default: 'original', offered: many}).offered).toHaveLength(MAX_OFFERED_THEMES);
  });
});
