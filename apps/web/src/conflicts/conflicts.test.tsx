// @vitest-environment happy-dom
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it, vi} from 'vitest';
import {LanguageProvider} from '../i18n/LanguageProvider';
import {loadWorkspaceNavigation} from '../shell/data';
import type {ObjectDescription, ObjectsClient} from '../objects/api';
import {conflictsFromApi, ConflictsError, createConflictsApiClient, type ConflictList, type ConflictsClient, type SettleResult} from './api';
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
    settle: vi.fn(async (): Promise<SettleResult> => ({dropped: [], hidden: 0})),
    dismiss: vi.fn(async () => undefined),
  };
}

async function waitFor(check: () => boolean) {
  for (let index = 0; index < 400 && !check(); index += 1) await act(async () => { await new Promise(resolve => setTimeout(resolve, 10)); });
}

async function open(client: ConflictsClient, language = 'en-GB', objectsClient = objects(), onNavigate: (route: string) => void = () => undefined, until = language === 'en-GB' ? 'Changes to review' : 'Alterações a rever') {
  await act(async () => root.render(<LanguageProvider preferred={[language]}><ConflictsProvider client={client}><ConflictsPage client={objectsClient} onNavigate={onNavigate} /></ConflictsProvider></LanguageProvider>));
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
    expect(plain(container.textContent)).toContain('Marta Lopes at the office saved a change on');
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

  it('shows nothing of a record that is no longer available, says its changes were not sent, and removes it only once confirmed', async () => {
    const client = host([{data: [{object: 'field_service:visit', record_id: 'a0V000000000000002', held_at: '2026-12-22T09:00:00Z', available: false, name: 'Leaked name', fields: [{field: 'x', office: 'leaked'}]}], names: {}}, {data: [], names: {}}]);
    await open(client);
    await waitFor(() => plain(container.textContent).includes('Record no longer available'));
    expect(plain(container.textContent)).toContain('Your changes to it were not sent.');
    expect(plain(container.textContent)).not.toContain('Leaked');
    expect(plain(container.textContent)).not.toContain('leaked');
    expect(container.querySelectorAll('input')).toHaveLength(0);
    await act(async () => button('Remove from the list')?.click());
    expect(client.dismiss).not.toHaveBeenCalled();
    expect(plain(container.textContent)).toContain('this can’t be undone');
    await act(async () => button('Cancel')?.click());
    expect(button('Remove from the list')).toBeDefined();
    await act(async () => button('Remove from the list')?.click());
    await act(async () => button('Remove')?.click());
    expect(client.dismiss).toHaveBeenCalledWith('field_service:visit', 'a0V000000000000002');
    await waitFor(() => plain(container.textContent).includes('Nothing to review'));
  });

  it('says the changes were kept and links to the kept draft only when the host kept one', async () => {
    const kept = '01890000-0000-7000-8000-0000000000cc';
    const navigate = vi.fn();
    const client = host([{data: [
      {object: 'field_service:visit', record_id: 'a0V000000000000002', held_at: '2026-12-22T09:00:00Z', available: false, kept_draft: kept},
      {object: 'field_service:visit', record_id: 'a0V000000000000003', held_at: '2026-12-22T09:00:00Z', available: false},
      // Not a draft id: shown as not kept, never as a link.
      {object: 'field_service:visit', record_id: 'a0V000000000000004', held_at: '2026-12-22T09:00:00Z', available: false, kept_draft: 'javascript:alert(1)'},
    ], names: {}}]);
    await open(client, 'en-GB', objects(), navigate);
    await waitFor(() => plain(container.textContent).includes('Record no longer available'));
    const cards = [...container.querySelectorAll('section.conflict-card--unavailable')];
    expect(cards).toHaveLength(3);
    expect(plain(cards[0].textContent)).toContain('but they were kept in your drafts');
    expect(plain(cards[1].textContent)).toContain('Your changes to it were not sent.');
    expect(plain(cards[1].textContent)).not.toContain('kept');
    expect(plain(cards[2].textContent)).not.toContain('kept');
    const links = container.querySelectorAll('a');
    expect(links).toHaveLength(1);
    expect(links[0].getAttribute('href')).toBe(`/drafts?draft=${kept}`);
    expect(plain(links[0].textContent)).toBe('Open your kept changes');
    expect(links[0].className).toBe('conflict-card__kept-link');
    await act(async () => links[0].click());
    expect(navigate).toHaveBeenCalledWith(`/drafts?draft=${kept}`);
    // Removing it says the kept changes stay.
    await act(async () => (cards[0].querySelector('button') as HTMLButtonElement).click());
    expect(plain(cards[0].textContent)).toContain('Your kept changes stay in your drafts.');
    expect(plain(cards[0].textContent)).not.toContain('can’t be undone');
  });

  it('keeps two cards for one record apart: each its own heading, and its own confirm', async () => {
    const record = 'a0V000000000000002';
    const visit = cancelledVisit({record_id: record, held_at: '2026-12-22T11:00:00Z'});
    const client = host([{data: [
      {object: 'field_service:visit', record_id: record, held_at: '2026-12-22T09:00:00Z', available: false},
      {object: 'field_service:visit', record_id: record, held_at: '2026-12-22T10:00:00Z', available: false, kept_draft: '01890000-0000-7000-8000-0000000000cc'},
      ...visit.data,
    ], names: visit.names}]);
    await open(client);
    await waitFor(() => container.querySelectorAll('section.conflict-card').length === 3);
    const cards = [...container.querySelectorAll('section.conflict-card')];
    const ids = cards.map(card => card.getAttribute('aria-labelledby'));
    expect(new Set(ids).size).toBe(3);
    for (const card of cards) {
      const heading = document.getElementById(card.getAttribute('aria-labelledby') ?? '');
      expect(heading).not.toBeNull();
      expect(card.contains(heading)).toBe(true);
    }
    expect(new Set([...container.querySelectorAll('[id]')].map(element => element.id)).size).toBe(container.querySelectorAll('[id]').length);
    // Removing the second asks on the second only.
    await act(async () => (cards[1].querySelector('button') as HTMLButtonElement).click());
    expect(cards[1].querySelector('.conflict-card__confirm')).not.toBeNull();
    expect(cards[0].querySelector('.conflict-card__confirm')).toBeNull();
    expect(plain(cards[1].textContent)).toContain('Your kept changes stay in your drafts.');
  });

  it('offers to try again when the record’s object could not be described, without calling it gone', async () => {
    const objectsClient = objects();
    (objectsClient.describe as ReturnType<typeof vi.fn>).mockRejectedValueOnce(new Error('offline'));
    await open(host([cancelledVisit()]), 'en-GB', objectsClient);
    await waitFor(() => plain(container.textContent).includes('This record’s details could not be loaded'));
    expect(plain(container.textContent)).not.toContain('Record no longer available');
    await act(async () => button('Try again')?.click());
    await waitFor(() => plain(container.textContent).includes('Cancelled'));
    expect(objectsClient.describe).toHaveBeenCalledTimes(2);
  });

  it('describes each object once, however often the list is looked at again', async () => {
    const objectsClient = objects();
    const client = host([cancelledVisit()]);
    await open(client, 'en-GB', objectsClient);
    await waitFor(() => plain(container.textContent).includes('Cancelled'));
    for (let index = 0; index < 3; index += 1) {
      await act(async () => document.dispatchEvent(new Event('visibilitychange')));
      await act(async () => { await new Promise(resolve => setTimeout(resolve, 10)); });
    }
    expect((client.list as ReturnType<typeof vi.fn>).mock.calls.length).toBeGreaterThan(1);
    expect(objectsClient.describe).toHaveBeenCalledTimes(1);
  });

  it('forgets the member’s choices when the record is held again with other values', async () => {
    const changed = cancelledVisit();
    changed.data[0].fields[0] = {...changed.data[0].fields[0], office: 'scheduled'};
    const client = host([cancelledVisit(), changed]);
    await open(client);
    await waitFor(() => radio('Status', 'Keep mine') !== undefined);
    await act(async () => radio('Status', 'Keep mine')?.click());
    expect(radio('Status', 'Keep mine')?.checked).toBe(true);
    await act(async () => document.dispatchEvent(new Event('visibilitychange')));
    await waitFor(() => plain([...container.querySelectorAll('.conflict-value--office dd')][0]?.textContent) === 'Scheduled');
    expect(radio('Status', 'Keep mine')?.checked).toBe(false);
    expect(button('Apply my choices')?.disabled).toBe(true);
  });

  it('asks about a deletion before any choice, and sends the answer with it', async () => {
    const client = host([cancelledVisit({deletion: 'deleted_on_server', fields: []})]);
    await open(client);
    await waitFor(() => plain(container.textContent).includes('The office deleted this record'));
    for (const name of ['Apply my choices', 'Keep all mine', 'Use all the office’s']) expect(button(name)?.disabled).toBe(true);
    expect(plain(container.textContent)).toContain('Choose what happens to the deletion first.');
    await act(async () => radio('The office deleted this record', 'Restore it with my changes')?.click());
    expect(button('Keep all mine')?.disabled).toBe(false);
    await act(async () => button('Keep all mine')?.click());
    expect(client.settle).toHaveBeenLastCalledWith('field_service:visit', 'a0V000000000000001', {choice: 'mine', keepDeletion: false});
  });

  it('keeps the office’s value for a field the member can no longer change', async () => {
    const list = cancelledVisit();
    list.data[0].fields[0] = {...list.data[0].fields[0], editable: false};
    const client = host([list]);
    await open(client);
    await waitFor(() => plain(container.textContent).includes('You can no longer change this field'));
    expect(radio('Status', 'Keep mine')).toBeUndefined();
    await act(async () => radio('Note', 'Keep mine')?.click());
    await act(async () => button('Apply my choices')?.click());
    expect(client.settle).toHaveBeenCalledWith('field_service:visit', 'a0V000000000000001', {choice: 'fields', fields: {'field_service:status': 'office', 'field_service:note': 'mine'}});
  });

  it('says some changes are dropped when only fields the member may not read conflict', async () => {
    const client = host([cancelledVisit({fields: [], hidden: 1})]);
    await open(client);
    await waitFor(() => plain(container.textContent).includes('Some changes were dropped because those fields no longer exist or are not available to you.'));
    expect(container.querySelectorAll('fieldset')).toHaveLength(0);
    expect(button('Apply my choices')?.disabled).toBe(false);
    await act(async () => button('Apply my choices')?.click());
    expect(client.settle).toHaveBeenCalledWith('field_service:visit', 'a0V000000000000001', {choice: 'fields', fields: {}});
  });

  it('names what the rules refused by field, with no try again', async () => {
    const client = host([cancelledVisit()]);
    client.settle.mockRejectedValueOnce(new ConflictsError('rejected', 'validation.failed', [{field: 'field_service:status', detail: 'A cancelled visit can’t be started'}]));
    await open(client);
    await waitFor(() => button('Keep all mine') !== undefined);
    await act(async () => button('Keep all mine')?.click());
    await waitFor(() => plain(container.textContent).includes('Your values weren’t accepted'));
    expect(plain(container.querySelector('.conflict-card__issues')?.textContent)).toBe('Status: A cancelled visit can’t be started');
    expect(button('Try again')).toBeUndefined();
    expect(plain(container.textContent)).not.toContain('Try again in a moment');
  });

  it('says when the member may no longer change the record', async () => {
    const client = host([cancelledVisit()]);
    client.settle.mockRejectedValueOnce(new ConflictsError('denied', 'auth.permission_denied'));
    await open(client);
    await waitFor(() => button('Keep all mine') !== undefined);
    await act(async () => button('Keep all mine')?.click());
    await waitFor(() => plain(container.textContent).includes('You can no longer change this record.'));
  });

  it('names the changes that were not kept, and moves to the page heading', async () => {
    const client = host([cancelledVisit(), {data: [], names: {}}]);
    client.settle.mockResolvedValueOnce({dropped: [{field: 'field_service:note', label: 'Note'}], hidden: 1});
    await open(client);
    await waitFor(() => button('Keep all mine') !== undefined);
    await act(async () => button('Keep all mine')?.click());
    await waitFor(() => plain(container.textContent).includes('Nothing to review'));
    const said = plain(container.querySelector('[aria-live="polite"]')?.textContent);
    expect(said).toContain('These changes weren’t kept because you can no longer make them: Note.');
    expect(said).toContain('Some changes were dropped');
    await act(async () => { await new Promise(resolve => setTimeout(resolve, 30)); });
    expect(document.activeElement).toBe(container.querySelector('h1'));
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
    expect(text).toContain('Marta Lopes, no escritório, guardou uma alteração em ');
    expect(text).not.toContain(' às ');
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

describe('the host’s settle', () => {
  const answer = (status: number, body: unknown) => vi.fn(async () => new Response(JSON.stringify(body), {status, headers: {'content-type': 'application/json'}}));

  it('sends the deletion answer with every choice, and reads what was not kept', async () => {
    const fetcher = answer(200, {dropped: [{field: 'custom:note', label: 'Note'}, {field: 3}], hidden: 2});
    const client = createConflictsApiClient('ws', fetcher as unknown as typeof fetch);
    expect(await client.settle('custom:visit', 'a0V1', {choice: 'office', keepDeletion: true})).toEqual({dropped: [{field: 'custom:note', label: 'Note'}], hidden: 2});
    const [, init] = fetcher.mock.calls[0] as unknown as [string, RequestInit];
    expect(JSON.parse(String(init.body))).toEqual({choice: 'office', keep_deletion: true});
  });

  it('tells a refusal by the rules from a record the member may no longer change', async () => {
    const rejected = createConflictsApiClient('ws', answer(400, {code: 'validation.failed', errors: [{field: 'custom:status', code: 'rule', detail: 'No'}]}) as unknown as typeof fetch);
    await expect(rejected.settle('custom:visit', 'a0V1', {choice: 'mine'})).rejects.toMatchObject({kind: 'rejected', issues: [{field: 'custom:status', detail: 'No'}]});
    const denied = createConflictsApiClient('ws', answer(403, {code: 'auth.permission_denied'}) as unknown as typeof fetch);
    await expect(denied.settle('custom:visit', 'a0V1', {choice: 'mine'})).rejects.toMatchObject({kind: 'denied'});
    const invalid = createConflictsApiClient('ws', answer(400, {code: 'sync.choice_invalid'}) as unknown as typeof fetch);
    await expect(invalid.settle('custom:visit', 'a0V1', {choice: 'mine'})).rejects.toMatchObject({kind: 'invalid'});
  });
});
