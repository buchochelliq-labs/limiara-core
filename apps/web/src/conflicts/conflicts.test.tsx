// @vitest-environment happy-dom
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it, vi} from 'vitest';
import {LanguageProvider} from '../i18n/LanguageProvider';
import {loadWorkspaceNavigation} from '../shell/data';
import type {ObjectDescription, ObjectsClient} from '../objects/api';
import {conflictsFromApi, ConflictsError, type ConflictList, type ConflictsClient} from './api';
import {ConflictsProvider} from './context';
import {ConflictsNotice, ConflictsPage, RecordConflictNotice} from './ConflictsPage';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

let container: HTMLDivElement;
let root: Root;
beforeEach(() => {
  container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
});
afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

const plain = (text: string | null | undefined) => (text ?? '').replace(/[\u2068\u2069]/g, '');
const OFFICE = '01890000-0000-7000-8000-00000000000a';

/** The cancelled visit: the office set Cancelled, the member In progress with a note. */
function cancelledVisit(overrides: Record<string, unknown> = {}) {
  return {
    data: [{
      object: 'field_service:visit', record_id: 'a0V000000000000001', held_at: '2026-12-22T09:00:00Z', available: true,
      object_label: 'Visit', name_label: 'Visit name', name: 'Boiler service, Rua das Flores 12',
      office: {updated_at: '2026-12-22T08:40:00Z', updated_by: OFFICE}, deletion: null,
      fields: [
        {field: 'field_service:status', label: 'Status', type: 'picklist', editable: true, start: 'scheduled', office: 'cancelled', mine: 'in_progress'},
        {field: 'field_service:note', label: 'Note', type: 'long_text', editable: true, start: null, office: 'Customer cancelled by phone', mine: 'Gate code changed, parked at the back'},
        // Sent by a host it should not be, and never shown: the member may not read it.
        {field: 'field_service:access_code', label: 'Access code', type: 'text', editable: true, start: '1', office: 'office-secret', mine: 'my-secret'},
      ],
      ...overrides,
    }],
    names: {[OFFICE]: 'Marta Lopes'},
  };
}

const visitDescription = {
  apiName: 'field_service:visit', label: 'Visit', pluralLabel: 'Visits', nameLabel: 'Visit name',
  access: {read: true, create: true, edit: true, delete: true},
  fields: [
    {apiName: 'field_service:status', label: 'Status', type: 'picklist', options: [
      {value: 'scheduled', label: 'Scheduled', active: true, default: false},
      {value: 'in_progress', label: 'In progress', active: true, default: false},
      {value: 'cancelled', label: 'Cancelled', active: true, default: false},
    ], access: {read: true, edit: true}},
    {apiName: 'field_service:note', label: 'Note', type: 'long_text', options: [], access: {read: true, edit: true}},
    {apiName: 'field_service:access_code', label: 'Access code', type: 'text', options: [], access: {read: false, edit: false}},
  ],
} as unknown as ObjectDescription;

function objects(description: ObjectDescription | null = visitDescription): ObjectsClient {
  return {describe: vi.fn(async () => { if (!description) throw new Error('missing'); return structuredClone(description); })} as unknown as ObjectsClient;
}

function host(lists: Array<unknown | Error | 'pending'>): ConflictsClient & {settle: ReturnType<typeof vi.fn>; dismiss: ReturnType<typeof vi.fn>; list: ReturnType<typeof vi.fn>} {
  let call = 0;
  return {
    list: vi.fn(async () => {
      const next = lists[Math.min(call, lists.length - 1)];
      call += 1;
      if (next === 'pending') return new Promise<ConflictList>(() => undefined);
      if (next instanceof Error) throw next;
      return conflictsFromApi(next);
    }),
    settle: vi.fn(async () => undefined),
    dismiss: vi.fn(async () => undefined),
  };
}

async function waitFor(check: () => boolean) {
  for (let index = 0; index < 400 && !check(); index += 1) await act(async () => { await new Promise(resolve => setTimeout(resolve, 10)); });
}

async function open(client: ConflictsClient, language = 'en-GB', objectsClient = objects(), until = language === 'en-GB' ? 'Changes to review' : 'Alterações a rever') {
  await act(async () => root.render(<LanguageProvider preferred={[language]}><ConflictsProvider client={client}><ConflictsPage client={objectsClient} onNavigate={() => undefined} /></ConflictsProvider></LanguageProvider>));
  await waitFor(() => plain(container.textContent).includes(until));
}

const button = (name: string) => [...container.querySelectorAll('button')].find(item => plain(item.textContent) === name);
const radio = (legend: string, choice: string) => {
  const fieldset = [...container.querySelectorAll('fieldset')].find(item => plain(item.querySelector('legend')?.textContent) === legend);
  return [...(fieldset?.querySelectorAll('label') ?? [])].find(label => plain(label.textContent) === choice)?.querySelector('input');
};

describe('the conflict review', () => {
  it('shows a loading state while the list loads', async () => {
    await open(host(['pending']));
    expect(container.querySelector('[role="status"][aria-label="Loading changes to review"]')).not.toBeNull();
  });

  it('says when there is nothing to review', async () => {
    await open(host([{data: [], names: {}}]));
    await waitFor(() => plain(container.textContent).includes('Nothing to review'));
    expect(plain(container.textContent)).toContain('Your changes and the office’s are in step.');
  });

  it('offers to try again when the list cannot be loaded', async () => {
    const client = host([new ConflictsError('failed'), cancelledVisit()]);
    await open(client);
    await waitFor(() => button('Try again') !== undefined);
    expect(container.querySelector('[role="alert"]')).not.toBeNull();
    await act(async () => button('Try again')?.click());
    await waitFor(() => plain(container.textContent).includes('Boiler service'));
    expect(client.list).toHaveBeenCalledTimes(2);
  });

  it('says when the member may not review, and when the device must reach the server', async () => {
    await open(host([new ConflictsError('denied')]));
    await waitFor(() => plain(container.textContent).includes('You can’t review these changes'));
    act(() => root.unmount());
    root = createRoot(container);
    await open(host([new ConflictsError('locked')]));
    await waitFor(() => plain(container.textContent).includes('Connect to review changes'));
  });

  it('shows each field three ways, with labelled choices and none chosen', async () => {
    await open(host([cancelledVisit()]));
    await waitFor(() => plain(container.textContent).includes('Cancelled'));
    expect(plain(container.querySelector('h2')?.textContent)).toBe('Boiler service, Rua das Flores 12');
    expect(plain(container.textContent)).toContain('Marta Lopes at the office saved a change at');
    const status = [...container.querySelectorAll('fieldset')].find(item => plain(item.querySelector('legend')?.textContent) === 'Status');
    const values = [...(status?.querySelectorAll('.conflict-value') ?? [])].map(item => [plain(item.querySelector('dt')?.textContent), plain(item.querySelector('dd')?.textContent)]);
    expect(values).toEqual([['Before', 'Scheduled'], ['Office', 'Cancelled'], ['Yours', 'In progress']]);
    const note = [...container.querySelectorAll('fieldset')].find(item => plain(item.querySelector('legend')?.textContent) === 'Note');
    expect(plain(note?.querySelector('.conflict-value--start dd')?.textContent)).toBe('No value');
    expect(plain(note?.querySelector('.conflict-value--mine dd')?.textContent)).toBe('Gate code changed, parked at the back');
    for (const input of container.querySelectorAll<HTMLInputElement>('input[type="radio"]')) {
      expect(input.checked).toBe(false);
      expect(input.closest('label')).not.toBeNull();
    }
    expect(container.querySelectorAll('input[type="radio"]')).toHaveLength(4);
  });

  it('never shows a field the member may not read', async () => {
    await open(host([cancelledVisit()]));
    await waitFor(() => plain(container.textContent).includes('Cancelled'));
    const text = plain(container.textContent);
    expect(text).not.toContain('Access code');
    expect(text).not.toContain('secret');
  });

  it('applies per-field choices only once every field is chosen', async () => {
    const client = host([cancelledVisit(), {data: [], names: {}}]);
    await open(client);
    await waitFor(() => button('Apply my choices') !== undefined);
    const apply = button('Apply my choices');
    expect(apply?.disabled).toBe(true);
    const reason = container.querySelector(`#${apply?.getAttribute('aria-describedby') ?? 'none'}`);
    expect(plain(reason?.textContent)).toBe('Choose for 2 more items to apply your choices.');
    await act(async () => radio('Status', 'Keep mine')?.click());
    expect(plain(reason?.textContent)).toBe('Choose for 1 more item to apply your choices.');
    await act(async () => radio('Note', 'Use the office’s')?.click());
    expect(button('Apply my choices')?.disabled).toBe(false);
    await act(async () => button('Apply my choices')?.click());
    expect(client.settle).toHaveBeenCalledWith('field_service:visit', 'a0V000000000000001', {choice: 'fields', fields: {'field_service:status': 'mine', 'field_service:note': 'office'}});
    await waitFor(() => plain(container.textContent).includes('Nothing to review'));
    expect(plain(container.querySelector('[aria-live="polite"]')?.textContent)).toContain('is sent with the next sync');
  });

  it('keeps all mine or takes all the office’s in one step', async () => {
    const client = host([cancelledVisit()]);
    await open(client);
    await waitFor(() => button('Keep all mine') !== undefined);
    await act(async () => button('Keep all mine')?.click());
    expect(client.settle).toHaveBeenLastCalledWith('field_service:visit', 'a0V000000000000001', {choice: 'mine'});
    await waitFor(() => button('Use all the office’s')?.disabled === false);
    await act(async () => button('Use all the office’s')?.click());
    expect(client.settle).toHaveBeenLastCalledWith('field_service:visit', 'a0V000000000000001', {choice: 'office'});
  });

  it('says when a choice could not be saved, and keeps the record', async () => {
    const client = host([cancelledVisit()]);
    client.settle.mockRejectedValueOnce(new ConflictsError('failed'));
    await open(client);
    await waitFor(() => button('Keep all mine') !== undefined);
    await act(async () => button('Keep all mine')?.click());
    await waitFor(() => plain(container.textContent).includes('Your choice could not be saved'));
    expect(plain(container.textContent)).toContain('Boiler service');
  });

  it('renders hostile strings as inert text', async () => {
    const hostile = '<img src=x onerror="window.pwned=1"><script>window.pwned=1</script>';
    const list = cancelledVisit({name: hostile, object_label: '<b>Visit</b>'});
    list.data[0].fields[1] = {...list.data[0].fields[1], mine: hostile, office: 'javascript:alert(1)'};
    await open(host([list]));
    await waitFor(() => plain(container.textContent).includes('onerror'));
    expect(container.querySelector('img')).toBeNull();
    expect(container.querySelector('script')).toBeNull();
    expect(container.querySelector('b')).toBeNull();
    expect(container.querySelector('a')).toBeNull();
    expect(plain(container.querySelector('h2')?.textContent)).toBe(hostile);
    expect((window as {pwned?: number}).pwned).toBeUndefined();
  });

  it('shows nothing of a record that is no longer available, and lets it be removed', async () => {
    const client = host([{data: [{object: 'field_service:visit', record_id: 'a0V000000000000002', held_at: '2026-12-22T09:00:00Z', available: false, name: 'Leaked name', fields: [{field: 'x', office: 'leaked'}]}], names: {}}, {data: [], names: {}}]);
    await open(client);
    await waitFor(() => plain(container.textContent).includes('Record no longer available'));
    expect(plain(container.textContent)).not.toContain('Leaked');
    expect(plain(container.textContent)).not.toContain('leaked');
    expect(container.querySelectorAll('input')).toHaveLength(0);
    await act(async () => button('Remove from the list')?.click());
    expect(client.dismiss).toHaveBeenCalledWith('field_service:visit', 'a0V000000000000002');
    await waitFor(() => plain(container.textContent).includes('Nothing to review'));
  });

  it('treats a record whose object the member can no longer describe as unavailable', async () => {
    await open(host([cancelledVisit()]), 'en-GB', objects(null));
    await waitFor(() => plain(container.textContent).includes('Record no longer available'));
    expect(plain(container.textContent)).not.toContain('Boiler');
  });

  it('reads in European Portuguese', async () => {
    await open(host([cancelledVisit()]), 'pt-PT');
    await waitFor(() => button('Aplicar as minhas escolhas') !== undefined);
    const text = plain(container.textContent);
    expect(text).toContain('Alterações a rever');
    expect(text).toContain('Manter o meu');
    expect(text).toContain('Usar o do escritório');
    expect(text).toContain('Antes');
    expect(text).toContain('Escritório');
    expect(text).toContain('Escolha mais 2 itens para aplicar as suas escolhas.');
    expect(text).toContain('Marta Lopes, no escritório, guardou uma alteração');
  });
});

describe('the conflict notices', () => {
  async function notices(client: ConflictsClient | null, language = 'en-GB') {
    const navigate = vi.fn();
    await act(async () => root.render(<LanguageProvider preferred={[language]}><ConflictsProvider client={client}><ConflictsNotice onNavigate={navigate} /><RecordConflictNotice apiName="field_service:visit" recordId="a0V000000000000001" onNavigate={navigate} /></ConflictsProvider></LanguageProvider>));
    return navigate;
  }

  it('point to the review from Today and from the record', async () => {
    const navigate = await notices(host([cancelledVisit()]));
    await waitFor(() => plain(container.textContent).includes('1 record needs your review'));
    expect(plain(container.textContent)).toContain('This record has changes to review');
    const review = [...container.querySelectorAll('button')].filter(item => plain(item.textContent) === 'Review changes');
    expect(review).toHaveLength(2);
    await act(async () => review[0]?.click());
    expect(navigate).toHaveBeenCalledWith('/conflicts');
  });

  it('say nothing where there is nothing to review or the host keeps no conflicts', async () => {
    await notices(host([{data: [], names: {}}]));
    await act(async () => { await new Promise(resolve => setTimeout(resolve, 20)); });
    expect(plain(container.textContent)).toBe('');
    await notices(null);
    expect(plain(container.textContent)).toBe('');
  });

  it('read in European Portuguese', async () => {
    await notices(host([cancelledVisit()]), 'pt-PT');
    await waitFor(() => plain(container.textContent).includes('1 registo precisa da sua revisão'));
    expect(plain(container.textContent)).toContain('Rever alterações');
  });
});

describe('the host’s offer', () => {
  it('is taken only from contributions that say so exactly', async () => {
    const contributions = (extra: Record<string, unknown>) => vi.fn().mockResolvedValue({ok: true, json: async () => ({revision: 'r', permissions: [], navigation: [], ...extra})});
    try {
      vi.stubGlobal('fetch', contributions({}));
      expect((await loadWorkspaceNavigation('workspace-a')).syncConflicts).toBeUndefined();
      vi.stubGlobal('fetch', contributions({sync_conflicts: 'yes'}));
      expect((await loadWorkspaceNavigation('workspace-a')).syncConflicts).toBeUndefined();
      vi.stubGlobal('fetch', contributions({sync_conflicts: true}));
      expect((await loadWorkspaceNavigation('workspace-a')).syncConflicts).toBe(true);
    } finally {
      vi.unstubAllGlobals();
    }
  });
});

describe('the host’s list', () => {
  it('keeps only entries of the expected shape', () => {
    const list = conflictsFromApi({data: [
      {object: 'javascript:alert(1)', record_id: 'a0V1', available: true},
      {object: 'field_service:visit', record_id: '../../etc', available: true},
      {object: 'field_service:visit', record_id: 'a0V2', available: false, name: 'hidden'},
      null,
      'text',
    ], names: {a: 'Ana', b: 3}});
    expect(list.conflicts).toEqual([{available: false, object: 'field_service:visit', recordId: 'a0V2', heldAt: ''}]);
    expect(list.names).toEqual({a: 'Ana'});
    expect(conflictsFromApi(null)).toEqual({conflicts: [], names: {}});
  });
});
