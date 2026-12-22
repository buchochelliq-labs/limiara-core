// @vitest-environment happy-dom
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it, vi} from 'vitest';
import {LanguageProvider} from '../i18n';
import type {SpeechClient} from '../device/speech';
import {createFixtureObjectsClient, ObjectsApiError, type ObjectAccess, type ObjectDescription, type ObjectRecord, type ObjectsClient} from './api';
import {NotesSetting} from './NotesSetting';
import {ObjectRecordPage} from './ObjectPages';
import {appendVoiceNote, NOTES_MAX_CHARS, RecordNotes, SpeechContext} from './RecordNotes';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

const access: ObjectAccess = {read: true, create: true, edit: true, delete: true, view_all: false, modify_all: false};
const job = (extra: Partial<ObjectDescription> = {}): ObjectDescription => ({
  apiName: 'custom:job', label: 'Job', pluralLabel: 'Jobs', description: null, origin: 'workspace', keyPrefix: 'a01', nameLabel: 'Job name', inNavigation: true,
  sharingModel: 'read_write', grantHierarchy: true, trackHistory: false, notesEnabled: true, pathField: null, version: 4, access, fields: [], ...extra,
});
const boiler = (extra: Partial<ObjectRecord> = {}): ObjectRecord => ({
  id: 'a010000000000001', name: 'Boiler service', owner: null, createdAt: '2026-12-20T10:00:00Z', createdBy: null, updatedAt: '2026-12-20T10:00:00Z', updatedBy: null,
  version: 7, isDeleted: false, archivedAt: null, notes: '20 Dec 16:05, Rui: Customer prefers mornings.', values: {}, related: {}, relatedObjects: {}, ...extra,
});
type NotesClient = Pick<ObjectsClient, 'updateRecord' | 'getRecord'>;
const notesClient = (saved: (values: Record<string, unknown>) => ObjectRecord = values => boiler({version: 8, notes: values.notes as string | null})): NotesClient & {updateRecord: ReturnType<typeof vi.fn>; getRecord: ReturnType<typeof vi.fn>} => ({
  updateRecord: vi.fn(async (_object: string, _id: string, _version: number, values: Record<string, unknown>) => saved(values)),
  getRecord: vi.fn(async () => boiler()),
});
const speaking = (heard: string | null = 'Pressure was low, topped up to 1.5 bar.', available = true): SpeechClient & {listen: ReturnType<typeof vi.fn>; stop: ReturnType<typeof vi.fn>} => ({
  available: vi.fn(async () => available),
  listen: vi.fn(async () => heard),
  stop: vi.fn(async () => undefined),
});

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
  document.body.innerHTML = '';
  vi.useRealTimers();
});

const settle = () => act(async () => { for (let turn = 0; turn < 5; turn++) await new Promise(resolve => setTimeout(resolve, 0)); });
const button = (name: string) => Array.from(document.querySelectorAll('button')).find(item => item.textContent?.trim() === name);
const typeInto = (field: HTMLTextAreaElement, value: string) => {
  const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value')?.set;
  setter?.call(field, value);
  field.dispatchEvent(new Event('input', {bubbles: true}));
};

async function notes({client = notesClient(), object = job(), record = boiler(), canEdit = true, speech = null as SpeechClient | null, preferred = ['en-GB'], memberName = 'Ana Costa', onSaved = vi.fn()} = {}) {
  // Each case starts on a fresh page, as when the member opens the record.
  act(() => root.unmount());
  root = createRoot(container);
  await act(async () => root.render(<LanguageProvider preferred={preferred}><SpeechContext.Provider value={speech}>
    <RecordNotes client={client} object={object} record={record} canEdit={canEdit} memberName={memberName} onSaved={onSaved} />
  </SpeechContext.Provider></LanguageProvider>));
  await settle();
  // Portuguese messages load on demand.
  if (preferred[0] === 'pt-PT') for (let index = 0; index < 400 && !container.textContent?.includes('Notas'); index += 1) await act(async () => { await new Promise(resolve => setTimeout(resolve, 25)); });
  return {client, onSaved};
}

describe('the Notes section', () => {
  it('is hidden when the object has Notes turned off', async () => {
    await notes({object: job({notesEnabled: false})});
    expect(container.querySelector('.record-notes')).toBeNull();
    expect(container.textContent).not.toContain('Customer prefers mornings');
  });

  it('is hidden on the record page when Notes are off, and shown when on', async () => {
    const client = createFixtureObjectsClient();
    const id = '0000000000000001';
    const project = await client.describe('custom:project');
    await client.updateRecord('custom:project', id, (await client.getRecord('custom:project', id)).version, {notes: 'Kick-off on Monday.'});
    await act(async () => root.render(<ObjectRecordPage client={client} apiName="custom:project" recordId={id} onNavigate={vi.fn()} memberName="Hannah Carter" />));
    await settle();
    expect(container.querySelector('.record-notes')?.textContent).toContain('Kick-off on Monday.');
    await client.updateObject('custom:project', project.version, {notes_enabled: false});
    act(() => root.unmount());
    root = createRoot(container);
    await act(async () => root.render(<ObjectRecordPage client={client} apiName="custom:project" recordId={id} onNavigate={vi.fn()} memberName="Hannah Carter" />));
    await settle();
    expect(container.querySelector('h1')?.textContent).toBeTruthy();
    expect(container.querySelector('.record-notes')).toBeNull();
  });

  it('shows notes as inert text with their line breaks', async () => {
    const hostile = 'First line\n<img src=x onerror="window.__notesHacked=1">\n<b>bold</b>';
    await notes({record: boiler({notes: hostile})});
    const text = container.querySelector('.record-notes__text');
    expect(text?.textContent).toBe(hostile);
    expect(container.querySelector('.record-notes img, .record-notes b')).toBeNull();
    expect((window as {__notesHacked?: number}).__notesHacked).toBeUndefined();
  });

  it('gives a hint when empty, and is read-only without edit access', async () => {
    await notes({record: boiler({notes: null})});
    expect(container.textContent).toContain('No notes yet. Add what the next person should know.');
    expect(button('Edit notes')).toBeDefined();
    await notes({record: boiler({notes: null}), canEdit: false, speech: speaking()});
    expect(container.textContent).toContain('No notes yet.');
    expect(container.textContent).not.toContain('Add what the next person');
    expect(button('Edit notes')).toBeUndefined();
    expect(button('Voice note')).toBeUndefined();
  });

  it('saves an edit through the record update, with the record version', async () => {
    const {client, onSaved} = await notes();
    await act(async () => button('Edit notes')?.click());
    const field = container.querySelector<HTMLTextAreaElement>('textarea');
    expect(field?.value).toBe('20 Dec 16:05, Rui: Customer prefers mornings.');
    await act(async () => typeInto(field as HTMLTextAreaElement, 'Gate code 4411.\nRing twice.'));
    await act(async () => button('Save notes')?.click());
    await settle();
    expect(client.updateRecord).toHaveBeenCalledWith('custom:job', 'a010000000000001', 7, {notes: 'Gate code 4411.\nRing twice.'});
    expect(onSaved).toHaveBeenCalledWith(expect.objectContaining({version: 8, notes: 'Gate code 4411.\nRing twice.'}), 'Notes saved.');
  });

  it('clears the notes when the edit leaves them blank', async () => {
    const {client} = await notes();
    await act(async () => button('Edit notes')?.click());
    await act(async () => typeInto(container.querySelector('textarea') as HTMLTextAreaElement, '   '));
    await act(async () => button('Save notes')?.click());
    await settle();
    expect(client.updateRecord).toHaveBeenCalledWith('custom:job', 'a010000000000001', 7, {notes: null});
  });

  it('says when the notes are too long, in the member language', async () => {
    const tooLong = () => { throw new ObjectsApiError('invalid', 'validation.failed', [{field: 'notes', code: 'records.value_too_long', detail: 'use at most 32768 characters'}]); };
    await notes({client: notesClient(tooLong)});
    await act(async () => button('Edit notes')?.click());
    await act(async () => button('Save notes')?.click());
    await settle();
    expect(container.querySelector('[role="alert"], .ui-alert')?.textContent).toContain('Notes can hold at most 32,768 characters.');
    await notes({client: notesClient(tooLong), preferred: ['pt-PT']});
    await act(async () => button('Editar notas')?.click());
    await act(async () => button('Guardar notas')?.click());
    await settle();
    expect(container.textContent).toContain('As notas podem ter no máximo 32');
  });

  it('says when someone changed the record meanwhile', async () => {
    await notes({client: notesClient(() => { throw new ObjectsApiError('conflict', 'records.version_conflict'); })});
    await act(async () => button('Edit notes')?.click());
    await act(async () => button('Save notes')?.click());
    await settle();
    expect(container.textContent).toContain('Someone changed this record since you opened it.');
  });
});

describe('Voice note', () => {
  it('is offered only when the device can recognise speech and the member can edit', async () => {
    await notes({speech: null});
    expect(button('Voice note')).toBeUndefined();
    await notes({speech: speaking(null, false)});
    expect(button('Voice note')).toBeUndefined();
    await notes({speech: speaking(), canEdit: false});
    expect(button('Voice note')).toBeUndefined();
    await notes({speech: speaking()});
    expect(button('Voice note')).toBeDefined();
  });

  it('appends on a new paragraph, never over what is there', () => {
    expect(appendVoiceNote('Old note.\n', '22 Dec 10:32, Ana:', ' New one. ')).toBe('Old note.\n\n22 Dec 10:32, Ana: New one.');
    expect(appendVoiceNote(null, '22 Dec 10:32, Ana:', 'First.')).toBe('22 Dec 10:32, Ana: First.');
  });

  for (const [preferred, stamp] of [[['en-GB'], '22 Dec 10:32, Ana:'], [['pt-PT'], '22/12 10:32, Ana:']] as const) {
    it(`shows what was heard, then adds it signed with the date and time (${preferred[0]})`, async () => {
      vi.useFakeTimers({toFake: ['Date']});
      vi.setSystemTime(new Date(2026, 11, 22, 10, 32));
      const speech = speaking();
      const {client, onSaved} = await notes({speech, preferred: [...preferred]});
      const label = preferred[0] === 'pt-PT' ? 'Nota de voz' : 'Voice note';
      await act(async () => button(label)?.click());
      await settle();
      expect(speech.listen).toHaveBeenCalledWith(preferred[0] === 'pt-PT' ? 'pt-PT' : 'en');
      const heard = document.querySelector<HTMLTextAreaElement>('[role="dialog"] textarea');
      expect(heard?.value).toBe('Pressure was low, topped up to 1.5 bar.');
      await act(async () => typeInto(heard as HTMLTextAreaElement, 'Pressure was low, topped up to 1.5 bar. Replace the vessel.'));
      await act(async () => button(preferred[0] === 'pt-PT' ? 'Acrescentar às notas' : 'Add to notes')?.click());
      await settle();
      expect(client.updateRecord).toHaveBeenCalledWith('custom:job', 'a010000000000001', 7, {notes: `20 Dec 16:05, Rui: Customer prefers mornings.\n\n${stamp} Pressure was low, topped up to 1.5 bar. Replace the vessel.`});
      expect(onSaved).toHaveBeenCalledTimes(1);
      expect(document.querySelector('[role="dialog"]')).toBeNull();
    });
  }

  it('adds to the newer notes when the record changed meanwhile', async () => {
    vi.useFakeTimers({toFake: ['Date']});
    vi.setSystemTime(new Date(2026, 11, 22, 10, 32));
    const client = notesClient();
    client.updateRecord.mockRejectedValueOnce(new ObjectsApiError('conflict', 'records.version_conflict'));
    client.getRecord.mockResolvedValueOnce(boiler({version: 9, notes: 'Someone else wrote this.'}));
    await notes({client, speech: speaking('Done.')});
    await act(async () => button('Voice note')?.click());
    await settle();
    await act(async () => button('Add to notes')?.click());
    await settle();
    expect(client.updateRecord).toHaveBeenLastCalledWith('custom:job', 'a010000000000001', 9, {notes: 'Someone else wrote this.\n\n22 Dec 10:32, Ana: Done.'});
  });

  it('says before saving when the note would pass the limit', async () => {
    const {client} = await notes({speech: speaking('Too much.'), record: boiler({notes: 'n'.repeat(NOTES_MAX_CHARS - 5)})});
    await act(async () => button('Voice note')?.click());
    await settle();
    expect(document.querySelector('[role="dialog"]')?.textContent).toContain('With this note the notes would pass 32,768 characters.');
    expect(button('Add to notes')?.disabled).toBe(true);
    expect(client.updateRecord).not.toHaveBeenCalled();
  });

  it('stops a listen under way when the page goes away mid-listen', async () => {
    const speech = speaking();
    speech.listen.mockReturnValueOnce(new Promise<string>(() => undefined));
    await notes({speech});
    await act(async () => button('Voice note')?.click());
    expect(document.querySelector('[role="dialog"]')?.textContent).toContain('Listening on this device');
    expect(speech.stop).not.toHaveBeenCalled();
    act(() => root.unmount());
    root = createRoot(container);
    expect(speech.stop).toHaveBeenCalledTimes(1);
  });

  it('does not stop the shell when the dialog goes away after the listen ended', async () => {
    const speech = speaking();
    await notes({speech});
    await act(async () => button('Voice note')?.click());
    await settle();
    act(() => root.unmount());
    root = createRoot(container);
    expect(speech.stop).not.toHaveBeenCalled();
  });

  it('discards the text on Cancel, and stops a listen under way', async () => {
    const speech = speaking();
    let finish: (value: string) => void = () => undefined;
    speech.listen.mockReturnValueOnce(new Promise<string>(resolve => { finish = resolve; }));
    const {client} = await notes({speech});
    await act(async () => button('Voice note')?.click());
    expect(document.querySelector('[role="dialog"]')?.textContent).toContain('Listening on this device');
    await act(async () => button('Cancel')?.click());
    expect(speech.stop).toHaveBeenCalled();
    await act(async () => finish('Never shown.'));
    await settle();
    expect(document.querySelector('[role="dialog"]')).toBeNull();
    expect(document.body.textContent).not.toContain('Never shown.');
    expect(client.updateRecord).not.toHaveBeenCalled();
  });

  it('says why nothing was heard', async () => {
    const speech = speaking();
    const {SpeechError} = await import('../device/speech');
    speech.listen.mockRejectedValueOnce(new SpeechError('denied'));
    await notes({speech});
    await act(async () => button('Voice note')?.click());
    await settle();
    expect(document.querySelector('[role="dialog"]')?.textContent).toContain('Limiara may not use the microphone');
    expect(button('Try again')).toBeDefined();
  });
});

describe('the Notes switch in Object Manager', () => {
  it('sends notes_enabled with the object version', async () => {
    const updateObject = vi.fn(async () => job({notesEnabled: false, version: 5}));
    const onSaved = vi.fn();
    await act(async () => root.render(<LanguageProvider preferred={['en-GB']}><NotesSetting client={{updateObject}} object={job()} onSaved={onSaved} /></LanguageProvider>));
    await settle();
    const toggle = container.querySelector<HTMLInputElement>('input[role="switch"]');
    expect(toggle?.checked).toBe(true);
    expect(container.textContent).toContain('Turning it off hides notes everywhere');
    await act(async () => toggle?.click());
    await settle();
    expect(updateObject).toHaveBeenCalledWith('custom:job', 4, {notes_enabled: false});
    expect(onSaved).toHaveBeenCalledWith('Notes are off. They are hidden everywhere, and what they hold is kept.');
  });

  it('says when the member may not change objects', async () => {
    const updateObject = vi.fn(async () => { throw new ObjectsApiError('denied'); });
    await act(async () => root.render(<LanguageProvider preferred={['pt-PT']}><NotesSetting client={{updateObject}} object={job({notesEnabled: false})} onSaved={vi.fn()} /></LanguageProvider>));
    for (let index = 0; index < 400 && !container.textContent?.includes('Notas'); index += 1) await act(async () => { await new Promise(resolve => setTimeout(resolve, 25)); });
    await act(async () => container.querySelector<HTMLInputElement>('input[role="switch"]')?.click());
    await settle();
    expect(updateObject).toHaveBeenCalledWith('custom:job', 4, {notes_enabled: true});
    expect(container.textContent).toContain('Não tem permissão para alterar este objeto.');
  });
});
