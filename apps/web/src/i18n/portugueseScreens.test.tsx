// @vitest-environment happy-dom
// The everyday screens in European Portuguese (ADR 0042): each converted page
// says nothing in the source language, counts agree, and dates and numbers
// follow the resolved format locale rather than the browser's.
import React, {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it, vi} from 'vitest';
import source from '../locales/en.json';
import portuguese from '../locales/pt.json';
import {createFixtureContactsClient} from '../contacts/fixture-client';
import {PeopleDirectory} from '../contacts/PeopleDirectory';
import {PersonDetail} from '../contacts/PersonDetail';
import {PersonForm, validatePerson} from '../contacts/PersonForm';
import {actionName} from '../device/actionNames';
import {BatteryReports} from '../device/BatteryReports';
import type {EnergyClient} from '../device/energy';
import {autoBackupProblem, LocalBackups, RecoveryKeyNotice, RestoreBackup, type BackupActions} from '../device/LocalBackups';
import type {AutoBackupStatus} from '../device/session';
import {DeviceEnergyView} from '../devices/DeviceEnergyPage';
import type {SharedDay} from '../devices/energy';
import {createFixtureObjectsClient, type ObjectsClient} from '../objects/api';
import {ActivityTimeline} from '../objects/ActivityTimeline';
import {createCalendarFixtureClient} from '../objects/calendarFixture';
import {calendarFieldsOf} from '../objects/calendarRange';
import {HistoryPanel} from '../objects/HistoryPanel';
import {NewRecordPage, ObjectHome, ObjectRecordPage, RecordForm} from '../objects/ObjectPages';
import {RecordCalendar} from '../objects/RecordCalendar';
import {SharingPanel} from '../objects/SharingPanel';
import {FieldArrangement} from '../plugin-ui/extension-fields/FieldArrangement';
import {UserRecordView} from '../users/UserRecordPage';
import {activeText, LanguageProvider, loadMessages, type MessageId} from '.';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

const noop = () => undefined;
let container: HTMLDivElement;
let root: Root;
beforeEach(() => {
  window.localStorage.clear();
  vi.spyOn(window, 'matchMedia').mockImplementation(query => ({matches: false, media: query, onchange: null, addEventListener: noop, removeEventListener: noop, addListener: noop, removeListener: noop, dispatchEvent: () => false}) as MediaQueryList);
  container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
});
afterEach(() => {
  act(() => root.unmount());
  container.remove();
  vi.restoreAllMocks();
});

const plain = (text: string | null | undefined) => (text ?? '').replace(/[\u2068\u2069]/g, '').replace(/[\u00a0\u202f]/g, ' ');
const shown = () => plain(container.textContent);

async function show(page: React.ReactNode) {
  const messages = await loadMessages('pt-PT');
  await act(async () => root.render(<LanguageProvider initial={{language: 'pt-PT', messages}} preferred={['pt-PT']}>{page}</LanguageProvider>));
  await act(async () => { for (let i = 0; i < 6; i += 1) await new Promise(resolve => setTimeout(resolve, 0)); });
}

/** Source messages without values whose Portuguese differs: none may be drawn or named on a page in Portuguese. */
const untranslated = new Set(Object.entries(source as Record<string, string>)
  .filter(([id, text]) => !text.includes('{') && !text.includes('<') && (portuguese as Record<string, string>)[id] !== text)
  .map(([, text]) => text));

/** What the page still says in the source language: text nodes and accessible names. `except` lists labels that are data. */
function leftInEnglish(except: readonly string[] = []): string[] {
  const texts: string[] = [];
  const walker = document.createTreeWalker(container, NodeFilter.SHOW_TEXT);
  while (walker.nextNode()) texts.push(plain(walker.currentNode.textContent).trim());
  for (const element of container.querySelectorAll('[aria-label], [title], [placeholder]')) {
    for (const name of ['aria-label', 'title', 'placeholder']) texts.push(plain(element.getAttribute(name)).trim());
  }
  return texts.filter(text => untranslated.has(text) && !except.includes(text));
}

async function apollo(client: ObjectsClient) {
  const object = await client.describe('custom:project');
  return {object, record: await client.getRecord('custom:project', '0000000000000001')};
}

describe('record pages in Portuguese', () => {
  it('shows the list, a record, a new record and their errors', async () => {
    const client = createFixtureObjectsClient();
    const {object} = await apollo(client);
    const data = [object.label, object.pluralLabel, object.nameLabel, ...object.fields.flatMap(field => [field.label, ...field.options.map(option => option.label)])];
    for (const page of [
      <ObjectHome key="list" client={client} apiName={object.apiName} onNavigate={noop} />,
      <ObjectRecordPage key="record" client={client} apiName={object.apiName} recordId="0000000000000001" onNavigate={noop} />,
      <NewRecordPage key="new" client={client} apiName={object.apiName} onNavigate={noop} />,
      <ObjectHome key="no-object" client={client} apiName="custom:none" onNavigate={noop} />,
      <ObjectRecordPage key="no-record" client={client} apiName={object.apiName} recordId="none" onNavigate={noop} />,
    ]) {
      await show(page);
      expect(shown()).not.toBe('');
      expect(leftInEnglish(data)).toEqual([]);
    }
  });

  it('shows the form, and says what is missing', async () => {
    const client = createFixtureObjectsClient();
    const {object} = await apollo(client);
    await show(<RecordForm client={client} object={object} onCancel={noop} onSaved={noop} />);
    const labels = [object.label, object.nameLabel, ...object.fields.flatMap(field => [field.label, field.description ?? '', ...field.options.map(option => option.label)])];
    expect(leftInEnglish(labels)).toEqual([]);
    expect(shown()).toContain('Cancelar');
  });

  it('shows history, sharing and activity', async () => {
    const client = createFixtureObjectsClient();
    const {object, record} = await apollo(client);
    await show(<>
      <HistoryPanel client={client} object={object} record={record} onNavigate={noop} />
      <SharingPanel client={client} object={object} record={record} onTransferred={noop} />
      <ActivityTimeline client={client} apiName={object.apiName} recordId={record.id} recordName={record.name} actions={[]} onRun={noop} onNavigate={noop} />
    </>);
    expect(shown()).toContain('Histórico');
    expect(leftInEnglish([object.label, ...object.fields.map(field => field.label)])).toEqual([]);
  });

  it('shows the calendar with Portuguese names, whatever the browser’s language is', async () => {
    vi.spyOn(navigator, 'language', 'get').mockReturnValue('en-US');
    const today = new Date(2026, 11, 9);
    const client = createCalendarFixtureClient({today});
    const object = await client.describe('custom:visit');
    await show(<RecordCalendar client={client} object={object} fields={calendarFieldsOf(object)} today={today} onOpen={noop} onNew={noop} />);
    expect(shown()).toContain('dezembro de 2026');
    expect(shown()).toContain('Hoje');
    // Decided 2026-12-25: Monday, where CLDR has Sunday for Portugal.
    expect(container.querySelector('thead th')?.textContent).toContain('segunda');
    expect(leftInEnglish()).toEqual([]);
  });

  describe('starts the week on Monday', () => {
    const sunday = new Date(2026, 11, 13);
    const press = async (key: string) => {
      const cell = document.activeElement as HTMLElement;
      await act(async () => { cell.dispatchEvent(new KeyboardEvent('keydown', {key, bubbles: true, cancelable: true})); });
      return (document.activeElement as HTMLElement).closest('[data-day]')?.getAttribute('data-day');
    };
    const open = async (view: 'month' | 'week', compact = false, preferred = ['pt-PT']) => {
      vi.spyOn(window, 'matchMedia').mockImplementation(query => ({matches: compact, media: query, onchange: null, addEventListener: noop, removeEventListener: noop, addListener: noop, removeListener: noop, dispatchEvent: () => false}) as MediaQueryList);
      const client = createCalendarFixtureClient({today: sunday});
      const query = vi.spyOn(client, 'query');
      const object = await client.describe('custom:visit');
      // Chosen in Settings, so it holds whatever the device prefers.
      window.localStorage.setItem('limiara.shell.language.v1', 'pt-PT');
      const messages = await loadMessages('pt-PT');
      await act(async () => root.render(<LanguageProvider initial={{language: 'pt-PT', messages}} preferred={preferred}><RecordCalendar client={client} object={object} fields={calendarFieldsOf(object)} today={sunday} onOpen={noop} onNew={noop} /></LanguageProvider>));
      await act(async () => { for (let i = 0; i < 6; i += 1) await new Promise(resolve => setTimeout(resolve, 0)); });
      if (view === 'week') {
        await act(async () => { [...container.querySelectorAll('button')].find(item => item.textContent === 'Semana')?.click(); });
        await act(async () => { for (let i = 0; i < 6; i += 1) await new Promise(resolve => setTimeout(resolve, 0)); });
      }
      return {asked: () => String(query.mock.calls.at(-1)?.[0])};
    };
    const iso = (day: number) => new Date(2026, 11, day).toISOString().slice(0, 10);

    it('in the month, whatever region the device has, and under the keyboard', async () => {
      await open('month', false, ['en-US']);
      expect(container.querySelector('thead th abbr')?.getAttribute('title')).toBe('segunda-feira');
      expect(container.querySelector('tbody td')?.getAttribute('data-day')).toBe('2026-11-30');
      container.querySelector<HTMLElement>('[data-day="2026-12-13"] [tabindex="0"], [data-day="2026-12-13"][tabindex="0"]')?.focus();
      expect(await press('Home')).toBe('2026-12-07');
      expect(await press('End')).toBe('2026-12-13');
    });

    it('in the week, its title, the range asked of the engine, and the next week', async () => {
      const {asked} = await open('week');
      const title = () => plain(container.querySelector('h2')?.textContent);
      expect(title()).toMatch(/^07.*13/);
      expect(asked()).toContain(iso(7));
      expect(asked()).toContain(iso(14));
      await act(async () => { container.querySelector<HTMLButtonElement>('button[aria-label^="Semana seguinte"], button[aria-label^="Próxima semana"]')?.click(); });
      await act(async () => { for (let i = 0; i < 6; i += 1) await new Promise(resolve => setTimeout(resolve, 0)); });
      expect(title()).toMatch(/^14.*20/);
      expect(asked()).toContain(iso(21));
    });

    it('in the agenda on a phone', async () => {
      const {asked} = await open('month', true);
      const days = [...container.querySelectorAll('.record-calendar__strip button')].map(item => plain(item.getAttribute('aria-label') ?? item.textContent));
      expect(days).toHaveLength(7);
      expect(days[0]).toContain('segunda-feira');
      expect(days[6]).toContain('domingo');
      expect(asked()).toContain(iso(7));
    });
  });

  it('agrees calendar counts', async () => {
    await show(null);
    expect(plain(activeText('objects.calendar.day_entries', {day: 'segunda-feira', count: 1}))).toBe('segunda-feira, 1 item');
    expect(plain(activeText('objects.calendar.day_entries', {day: 'segunda-feira', count: 2}))).toBe('segunda-feira, 2 itens');
  });
});

describe('contacts in Portuguese', () => {
  /** The labels of the plugin's own pages, which are translated with the plugin (ADR 0042 §4). */
  const pluginLabels = () => {
    const files = import.meta.glob<{default: unknown}>('../../../../plugins/contacts/ui/{pages,resources}/*.json', {eager: true});
    const labels: string[] = [];
    const walk = (value: unknown) => {
      if (typeof value === 'string') labels.push(value);
      else if (value && typeof value === 'object') Object.values(value).forEach(walk);
    };
    Object.values(files).forEach(file => walk(file.default));
    return labels;
  };

  it('shows a person, the form and the directory, but for the labels the plugin declares', async () => {
    const client = createFixtureContactsClient();
    for (const page of [
      <PersonDetail key="detail" client={client} workspaceId={client.workspaceId} personId="maya-patel" onNavigate={noop} />,
      <PersonForm key="form" client={client} personId="maya-patel" onNavigate={noop} />,
      <PersonForm key="missing" client={client} personId="nobody" onNavigate={noop} />,
      <PeopleDirectory key="list" client={client} route="/contacts" onNavigate={noop} />,
    ]) {
      await show(page);
      expect(leftInEnglish(pluginLabels())).toEqual([]);
    }
    expect(document.title).toBe('\u2068Pessoas\u2069 - Limiara');
  });

  it('says what a form entry needs', async () => {
    await show(null);
    expect(validatePerson({full_name: '', email: 'x', telephone: '12'})).toEqual({
      full_name: 'Introduza o nome completo da pessoa.',
      email: 'Introduza um endereço de e-mail válido.',
      telephone: 'Introduza um número de telefone com, pelo menos, 7 algarismos.',
    });
    expect(activeText('contacts.people.count', {count: 1})).toBe('1 pessoa');
    expect(activeText('contacts.people.count', {count: 3})).toBe('3 pessoas');
  });

  it('arranges fields', async () => {
    await show(<FieldArrangement recordNoun="person" status="ready" zones={[]} fields={[]} placements={[]} hostFields={{}} onSave={async () => ({status: 'saved'})} onClose={noop} />);
    expect(shown()).toContain('em todas as pessoas');
    expect(leftInEnglish()).toEqual([]);
  });
});

describe('a member in Portuguese', () => {
  it('shows every state', async () => {
    for (const load of [
      {status: 'ready' as const, user: {id: 'u1', name: 'Ana Silva', email: null, roles: [], manager: null, createdAt: '2026-12-07T09:30:00Z'}},
      {status: 'ready' as const, user: {id: 'u1', name: 'Ana Silva'}},
      {status: 'loading' as const}, {status: 'missing' as const}, {status: 'unavailable' as const},
    ]) {
      await show(<UserRecordView load={load} title="Ana Silva" onRetry={noop} />);
      expect(leftInEnglish()).toEqual([]);
    }
  });
});

describe('the device’s pages in Portuguese', () => {
  const backedUp: AutoBackupStatus = {on: true, folderName: 'Cópias', lastBackupAt: '2026-12-07T09:30:00Z', failure: null};
  const actions = {} as BackupActions;

  it('shows backups, on and off, and the recovery key warning', async () => {
    for (const autoBackup of [backedUp, {...backedUp, lastBackupAt: null}, {...backedUp, folderName: null}, {on: false, folderName: null, lastBackupAt: null, failure: null}]) {
      for (const keySharing of [true, false]) {
        await show(<><LocalBackups actions={actions} canAsk={false} autoBackup={autoBackup} keySharing={keySharing} onDone={noop} /><RestoreBackup actions={actions} onRestored={noop} /></>);
        expect(leftInEnglish()).toEqual([]);
      }
    }
    await show(<RecoveryKeyNotice recoveryKey="ABCD" onKept={noop} />);
    expect(shown()).toContain('Só é apresentada agora.');
    expect(leftInEnglish()).toEqual([]);
  });

  it('names the folder that failed, or says it was the chosen one', async () => {
    await show(null);
    const failure = {at: '2026-12-07T09:30:00Z', code: 'backup.folder_gone', stopped: true};
    expect(plain(autoBackupProblem({...backedUp, failure}))).toContain('à pasta “Cópias”.');
    expect(plain(autoBackupProblem({...backedUp, folderName: null, failure}))).toContain('à pasta escolhida.');
  });

  it('shows battery reports with Portuguese numbers and dates', async () => {
    const metrics = {
      kind: 'metrics', begin: '2026-12-06T00:00:00', end: '2026-12-06T23:59:00', cpuSeconds: 42.5, foregroundSeconds: 600, backgroundSeconds: 60,
      writtenBytes: 1500, wifiBytes: 0, cellularBytes: 0, appVersion: '1.0', actions: [{name: 'sync_push', count: 1, cpuSeconds: 1, writtenBytes: 0, averageSeconds: 0}],
    };
    const diagnostics = {kind: 'diagnostics', begin: '2026-12-06T00:00:00', end: '2026-12-06T23:59:00', hangs: 1, crashes: 2, cpuExceptions: 0, diskWriteExceptions: 0};
    const client = {
      reports: async () => ({available: true, keepDays: 30, reports: [metrics, diagnostics]}),
      sharing: async () => ({available: true, on: true, sentDays: 1, lastSentAt: '2026-12-07T09:30:00Z', deletionPending: false, problem: null}),
    } as unknown as EnergyClient;
    await show(<BatteryReports client={client} canShare onDone={noop} />);
    expect(shown()).toContain('42,5 s');
    expect(shown()).toContain('Diagnóstico: 1 vez em que deixou de responder, 2 encerramentos inesperados.');
    expect(shown()).toContain('tem 1 dia deste telemóvel. Último envio:');
    expect(shown()).toContain('Envio de alterações');
    expect(leftInEnglish()).toEqual([]);
  });

  it('compares devices, by action and by day', async () => {
    const row = {
      device: {id: 'd1', platform: 'ios', name: null, member: {id: 'u1', name: null}}, day: '2026-12-06', model: '', osVersion: '', appVersion: '1.0',
      totals: {cpuSeconds: 42.5, foregroundSeconds: 600}, actions: [{name: 'search', count: 1, cpuSeconds: 1.5, writtenBytes: 0, averageSeconds: 0.2}],
    } as unknown as SharedDay;
    for (const view of ['action', 'day'] as const) {
      await show(<DeviceEnergyView load={{status: 'ready', rows: [row], next: 'x', loadingMore: false, moreFailed: true}} period={30} view={view} onNavigate={noop} onPeriod={noop} onView={noop} onRetry={noop} onMore={noop} />);
      expect(shown()).toContain('Até agora, 1 resumo diário de 1 dispositivo.');
      expect(shown()).toContain('Dispositivo 1');
      expect(leftInEnglish()).toEqual([]);
    }
    expect(shown()).toContain('06/12/2026'.slice(6));
    expect(shown()).toContain('1 ação medida');
  });

  it('names every marked action the app knows, and keeps an unknown one', async () => {
    await show(null);
    for (const id of Object.keys(source).filter(key => key.startsWith('device.energy.action.'))) {
      expect(actionName(id.slice('device.energy.action.'.length))).toBe(activeText(id as MessageId));
    }
    expect(actionName('new_thing')).toBe('New thing');
    expect(actionName('constructor')).toBe('Constructor');
  });
});
