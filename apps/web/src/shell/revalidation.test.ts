import {describe, expect, it} from 'vitest';
import type {ThemesContribution} from '../themes/contributions';
import {revalidated} from './revalidation';

const themes = (fallback: string): ThemesContribution => ({default: fallback, offered: []});
const model = {activeWorkspaceId: 'ws-1', activationRevision: 'r1', themes: themes('original')};

describe('what a revalidation changes (review on #417)', () => {
  it('changes nothing when the contributions are the same', () => {
    expect(revalidated(model, {revision: 'r1', themes: themes('original')})).toBe('same');
  });

  it('takes a new default theme without a new revision, so no page is rebuilt', () => {
    expect(revalidated(model, {revision: 'r1', themes: themes('platform.themes:tuga')})).toBe('themes');
  });

  it('takes anything else as a new revision', () => {
    expect(revalidated(model, {revision: 'r2', themes: themes('original')})).toBe('revision');
    expect(revalidated(model, {revision: 'r2', themes: themes('platform.themes:tuga')})).toBe('revision');
  });
});
