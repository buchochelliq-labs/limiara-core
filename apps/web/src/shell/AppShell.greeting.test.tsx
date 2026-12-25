// @vitest-environment happy-dom
// Each language turns to its evening greeting at its own hour (ADR 0042 §3):
// the catalogue says which greeting 18:00 to 20:00 takes, not the shell.
import {renderToStaticMarkup} from 'react-dom/server';
import {afterEach, beforeEach, describe, expect, it, vi} from 'vitest';
import {LanguageProvider, loadMessages} from '../i18n';
import {AppShell} from './AppShell';
import {shellFixture} from './data';
import type {AppContribution, ShellViewModel} from './types';

const noop = () => undefined;
const ready = shellFixture('ready');
const people = ready.navigation[0];
const desk: AppContribution = {id: 'example.desk:desk', label: 'Desk', icon: 'cube', items: [{id: people.id, kind: 'object', label: people.label, route: people.route}]};
const homes: [string, ShellViewModel][] = [
  ['the workspace home', ready],
  ['an app’s Today', {...ready, apps: [desk]}],
];

beforeEach(() => {
  window.localStorage.clear();
  vi.useFakeTimers({toFake: ['Date']});
});
afterEach(() => { vi.useRealTimers(); });

describe('the greeting', () => {
  it.each(homes)('changes at each language’s own hour on %s', async (_home, model) => {
    for (const [language, morning, afternoon, evening, turns] of [
      ['en', 'Good morning', 'Good afternoon', 'Good evening', 18],
      ['pt-PT', 'Bom dia', 'Boa tarde', 'Boa noite', 20],
    ] as const) {
      const messages = await loadMessages(language);
      for (const [hour, minute] of [[11, 59], [12, 0], [17, 59], [18, 0], [19, 59], [20, 0]] as const) {
        vi.setSystemTime(new Date(2026, 11, 7, hour, minute));
        const markup = renderToStaticMarkup(<LanguageProvider initial={{language, messages}} preferred={[language]}><AppShell model={model} route="/" onNavigate={noop} onWorkspaceChange={noop} onRetry={noop} /></LanguageProvider>);
        expect(markup.includes('page-header__breadcrumb">Desk<')).toBe(model !== ready);
        const heading = /<h1[^>]*>(.*?)<\/h1>/.exec(markup)?.[1]?.replace(/<[^>]+>|[\u2066-\u2069]/g, '');
        expect(heading, `${language} at ${hour}:${minute}`).toBe(`${hour < 12 ? morning : hour < turns ? afternoon : evening}, Hannah`);
      }
    }
  });
});
