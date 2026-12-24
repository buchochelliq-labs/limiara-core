// @vitest-environment happy-dom
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it, vi} from 'vitest';
import {LanguageProvider} from '../i18n/LanguageProvider';
import {ObjectsApiError, type LookupRestore, type ObjectRecord, type ObjectsClient} from './api';
import {ObjectHome} from './ObjectPages';
import {createRowsFixtureClient, ROWS_OBJECT, rowsFixtureRecords} from './rowsFixture';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root;
let container: HTMLDivElement;
let narrow: boolean;

beforeEach(() => {
  narrow = true;
  vi.spyOn(window, 'matchMedia').mockImplementation(query => ({
    get matches() { return narrow; }, media: query, onchange: null,
    addEventListener: () => undefined, removeEventListener: () => undefined, addListener: () => undefined, removeListener: () => undefined, dispatchEvent: () => false,
  }) as unknown as MediaQueryList);
  container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
});
afterEach(() => {
  act(() => root.unmount());
  container.remove();
  vi.restoreAllMocks();
});

const deleted = (): ObjectRecord[] => rowsFixtureRecords().slice(0, 2).map(record => ({...record, isDeleted: true, version: 2, deletedAt: '2026-12-01T10:30:00Z', updatedAt: '2026-12-09T10:30:00Z'}));

/** The rows object with `records` in its bin; an undelete takes one out, or fails. */
function binClient(records = deleted(), outcome: ObjectsApiError | LookupRestore | null = null): ObjectsClient {
  let held = records;
  return {
    ...createRowsFixtureClient(),
    listRecords: vi.fn(async () => ({records: held, nextCursor: null})),
    undeleteRecord: vi.fn(async (_object: string, id: string) => {
      if (outcome instanceof ObjectsApiError) throw outcome;
      const found = held.find(record => record.id === id)!;
      held = held.filter(record => record.id !== id);
      return {...found, isDeleted: false, lookupsRestored: outcome};
    }),
  };
}

const settle = () => act(async () => { await new Promise(resolve => setTimeout(resolve, 0)); await new Promise(resolve => setTimeout(resolve, 0)); });
async function show(client: ObjectsClient, language = 'en-GB') {
  await act(async () => { root.render(<LanguageProvider preferred={[language]}><ObjectHome client={client} apiName={ROWS_OBJECT} onNavigate={() => undefined} requestedBin /></LanguageProvider>); });
  await vi.waitFor(async () => { await settle(); if (!container.querySelector('h1')?.textContent?.includes(language === 'pt-PT' ? 'eciclagem' : 'recycle bin')) throw new Error('not yet'); });
  await settle();
}
const words = () => (container.textContent ?? '').replace(/[\u2066-\u2069]/g, '');
const buttons = () => [...container.querySelectorAll('button')];
const restoreOf = (name: string) => buttons().find(item => item.getAttribute('aria-label')?.replace(/[\u2066-\u2069]/g, '').endsWith(name));

describe('the recycle bin on a phone', () => {
  it('lists rows with a detail, the day of the deletion and Restore', async () => {
    const client = binClient();
    await show(client);
    expect(container.querySelector('table')).toBeNull();
    const rows = [...container.querySelectorAll('.record-row')];
    expect(rows).toHaveLength(2);
    expect(rows[0]?.textContent).toContain('Boiler service');
    expect(rows[0]?.textContent).toContain('Ana Silva');
    expect(rows[0]?.textContent?.replace(/[\u2066-\u2069]/g, '')).toContain('Deleted 1 Dec 2026');
    // A deleted record has no page to open, and none of a live row's actions.
    expect(rows[0]?.querySelector('a')).toBeNull();
    expect(rows[0]?.querySelector('.record-row__more-button')).toBeNull();
    expect(restoreOf('Boiler service')?.textContent).toBe('Restore');
    await act(async () => { restoreOf('Boiler service')?.click(); });
    await settle();
    expect(client.undeleteRecord).toHaveBeenCalledWith(ROWS_OBJECT, 'apt0000000000001', 2);
    expect(container.querySelectorAll('.record-row')).toHaveLength(1);
    expect(words()).toContain('Boiler service was restored.');
  });

  it('keeps the table on a wide screen, with the day of the deletion', async () => {
    narrow = false;
    await show(binClient());
    expect(container.querySelector('.record-rows')).toBeNull();
    expect(container.querySelector('table')?.textContent).toContain('1 Dec 2026');
    expect(restoreOf('Boiler service')).toBeDefined();
  });
});

describe('a restore that fails', () => {
  it('says so at its row, once to a screen reader, until it works', async () => {
    for (const compact of [true, false]) {
      narrow = compact;
      const client = binClient(deleted(), new ObjectsApiError('conflict', 'records.duplicate_value'));
      await show(client);
      await act(async () => { restoreOf('Air-con repair')?.click(); });
      await settle();
      const spoken = [...container.querySelectorAll('[role="alert"], [role="status"], [aria-live]')].filter(item => item.textContent?.includes('could not be restored'));
      expect(spoken).toHaveLength(1);
      const [problem] = spoken;
      if (compact) expect(problem?.closest('.record-row')?.textContent).toContain('Air-con repair');
      else expect(problem?.closest('tr')?.previousElementSibling?.textContent).toContain('Air-con repair');
      // The next try clears it.
      vi.mocked(client.undeleteRecord).mockImplementation(async () => ({...deleted()[1]!, isDeleted: false, lookupsRestored: null}));
      await act(async () => { restoreOf('Air-con repair')?.click(); });
      await settle();
      expect(words()).not.toContain('could not be restored');
      expect(words()).toContain('Air-con repair was restored.');
      act(() => root.unmount());
      root = createRoot(container);
    }
  });
});

// People say a control's name to voice control and find text on a page by typing it, so no mark they
// cannot see may be in either: a value in a heading or a message is in a <bdi> instead (ADR 0042 §9).
describe('the text of the recycle bin', () => {
  const headings = () => [...container.querySelectorAll('h1, .page-header__breadcrumb')].map(item => item.textContent);
  const names = () => [...container.querySelectorAll('[aria-label]')].map(item => item.getAttribute('aria-label'));
  it('has no marks nobody can see, on a phone and on a wide screen', async () => {
    for (const compact of [true, false]) {
      narrow = compact;
      const client = binClient(deleted(), new ObjectsApiError('conflict', 'records.duplicate_value'));
      await show(client);
      expect(headings()).toEqual(['Objects / Appointment', 'Appointments recycle bin']);
      expect(names()).toContain('Restore Air-con repair');
      expect(names().join()).not.toMatch(/[\u2066-\u2069]/);
      expect([...container.querySelectorAll('label')].map(item => item.textContent).join()).not.toMatch(/[\u2066-\u2069]/);
      await act(async () => { restoreOf('Air-con repair')?.click(); });
      await settle();
      expect(container.querySelector('[role="alert"]')?.textContent).toBe('Air-con repair could not be restored because another record now uses one of its unique values.');
      vi.mocked(client.undeleteRecord).mockImplementation(async () => ({...deleted()[1]!, isDeleted: false, lookupsRestored: {restored: 2, skipped: 0}}));
      await act(async () => { restoreOf('Air-con repair')?.click(); });
      await settle();
      expect(container.querySelector('[role="status"]')?.textContent).toBe('Air-con repair was restored. 2 links to it were restored.');
      act(() => root.unmount());
      root = createRoot(container);
    }
  });
});

describe('the recycle bin in Portuguese', () => {
  it('is all in the member’s language, narrow and wide', async () => {
    for (const compact of [true, false]) {
      narrow = compact;
      await show(binClient(), 'pt-PT');
      for (const text of ['Reciclagem: ', 'Os registos eliminados são removidos definitivamente ao fim de 15 dias.', 'Restaurar', 'Voltar aos registos', 'Pesquisar']) expect(words()).toContain(text);
      expect(words()).not.toMatch(/Search|Restore|Deleted|recycle|Back to|Objects|Actions|filters/i);
      expect([...container.querySelectorAll('[aria-label],[placeholder]')].map(item => `${item.getAttribute('aria-label')} ${item.getAttribute('placeholder')}`).join()).not.toMatch(/Search|Restore|recycle/i);
      act(() => root.unmount());
      root = createRoot(container);
    }
  });

  it('says what a restore did, or why it failed', async () => {
    for (const [outcome, text] of [
      [{restored: 1, skipped: 2}, 'Boiler service foi restaurado. Foi reposta 1 ligação a este registo. 2 ligações não foram repostas'],
      [new ObjectsApiError('conflict', 'records.duplicate_value'), 'outro registo usa agora um dos seus valores únicos'],
      [new ObjectsApiError('conflict', 'records.master_deleted'), 'Restaure esse primeiro'],
      [new ObjectsApiError('conflict', 'records.version_conflict'), 'desde que a lista foi carregada'],
      [new ObjectsApiError('denied'), 'Não tem permissão'],
      [new ObjectsApiError('unavailable'), 'Não foi possível restaurar Boiler service'],
    ] as const) {
      await show(binClient(deleted(), outcome), 'pt-PT');
      await act(async () => { restoreOf('Boiler service')?.click(); });
      await settle();
      expect(words()).toContain(text);
      act(() => root.unmount());
      root = createRoot(container);
    }
  });

  it('says when it is empty, and when it could not be loaded', async () => {
    await show(binClient([]), 'pt-PT');
    expect(words()).toContain('A reciclagem está vazia');
    act(() => root.unmount());
    root = createRoot(container);
    await show({...binClient(), listRecords: async () => { throw new ObjectsApiError('unavailable'); }}, 'pt-PT');
    expect(words()).toContain('Não foi possível carregar a lista de registos');
    expect(words()).toContain('Tentar novamente');
  });
});
