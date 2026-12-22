// @vitest-environment happy-dom
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it, vi} from 'vitest';
import {SpeechContext} from '../device/speechContext';
import type {SpeechClient} from '../device/speech';
import {SpeechError} from '../device/speech';
import {LanguageProvider} from '../i18n';
import {createFixtureObjectsClient, ObjectsApiError, type ObjectDescription, type ObjectField, type ObjectRecord, type ObjectsClient, type RecordListQuery} from './api';
import {guidedCreatesFromApi, type CompositeCreate, type GuidedCreate} from './guided';
import {GuidedCreateModal} from './GuidedCreate';
import {dayFirst} from './VoiceAnswer';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

const access = {read: true, create: true, edit: true, delete: true, view_all: false, modify_all: false};
const user = {id: 'u1', name: 'Hannah'};

function field(apiName: string, label: string, type: ObjectField['type'], extra: Partial<ObjectField> = {}): ObjectField {
  return {apiName, label, description: null, type, origin: 'plugin', required: false, unique: false, indexed: false, options: [], referenceObject: null, deleteBehaviour: null, trackHistory: false, version: 1, ...extra};
}

function object(apiName: string, label: string, fields: ObjectField[], extra: Partial<ObjectDescription> = {}): ObjectDescription {
  return {apiName, label, pluralLabel: `${label}s`, description: null, origin: 'plugin', keyPrefix: 'a00', nameLabel: `${label} name`, inNavigation: true, sharingModel: 'private', grantHierarchy: false, trackHistory: false, notesEnabled: true, pathField: null, version: 1, access, fields, ...extra};
}

function record(id: string, name: string): ObjectRecord {
  return {id, name, owner: user, createdAt: '2026-12-01T09:00:00Z', createdBy: user, updatedAt: '2026-12-01T09:00:00Z', updatedBy: user, version: 1, isDeleted: false, archivedAt: null, values: {}, related: {}};
}

/** The server's labels are in the member's language: a Portuguese member is served Portuguese ones. */
function request(pt = false): ObjectDescription {
  const option = (value: string, en: string, ptLabel: string) => ({value, label: pt ? ptLabel : en, active: true, default: false});
  return object('ex.service:request', pt ? 'Pedido' : 'Request', [
    field('ex.service:visit', pt ? 'Visita' : 'Visit', 'date_time'),
    field('ex.service:price', pt ? 'Preço' : 'Price', 'currency'),
    field('ex.service:kind', pt ? 'Tipo' : 'Kind', 'picklist', {options: [option('boiler', 'Boiler', 'Caldeira'), option('heat_pump', 'Heat pump', 'Bomba de calor')]}),
    field('ex.service:email', 'Email', 'email'),
    field('ex.service:urgent', pt ? 'Urgente' : 'Urgent', 'boolean'),
    field('ex.service:address', pt ? 'Morada' : 'Address', 'address'),
    field('ex.service:customer', pt ? 'Cliente' : 'Customer', 'lookup'),
  ], pt ? {nameLabel: 'Assunto'} : {nameLabel: 'Subject'});
}
const person = object('ex.people:person', 'Person', [field('ex.people:phone', 'Phone', 'phone')]);

const work = (fields: string[]) => guidedCreatesFromApi([{
  id: 'ex.service:new_request', plugin: 'ex.service', label: 'New request', object: 'ex.service:request',
  steps: [{name: 'work', kind: 'fields', title: "What's needed?", fields}],
}])[0] as GuidedCreate;

const withCustomer = guidedCreatesFromApi([{
  id: 'ex.service:new_request', plugin: 'ex.service', label: 'New request', object: 'ex.service:request',
  steps: [
    {
      name: 'customer', kind: 'pick_or_create', title: 'Who is the customer?', objects: ['ex.people:person'],
      create_options: [{name: 'new_person', label: 'New person', records: [{name: 'person', object: 'ex.people:person', fields: ['ex.people:phone']}]}],
      sets: [{field: 'ex.service:customer', step: 'customer', part: 'id'}],
    },
    {name: 'work', kind: 'fields', title: "What's needed?", fields: ['name']},
  ],
}])[0] as GuidedCreate;

let container: HTMLDivElement;
let root: Root;
let sent: CompositeCreate[][];
let searched: RecordListQuery[];
let checked: {field: string; value: unknown}[];

function client(pt = false): ObjectsClient {
  return {
    ...createFixtureObjectsClient(),
    async describe(apiName) {
      const found = [request(pt), person].find(item => item.apiName === apiName);
      if (!found) throw new ObjectsApiError('missing');
      return found;
    },
    async listRecords(_apiName, query) {
      searched.push(query);
      return {records: query.search === 'Ana Silva' ? [record('per1', 'Ana Silva')] : [], nextCursor: null};
    },
    async checkValue(_apiName, fieldName, value) {
      checked.push({field: fieldName, value});
      // As the server would: this workspace refuses prices over 1000.
      if (fieldName === 'ex.service:price' && Number(value) > 1000) throw new ObjectsApiError('invalid', 'validation.failed', [{field: fieldName, code: 'rules.failed', detail: 'Prices over 1000 need a quote'}]);
      return {value, phone: null};
    },
    async composite(operations) {
      sent.push([...operations]);
      return operations.map((operation, index) => ({reference: operation.reference, record: record(`id${index}`, 'Made')}));
    },
  };
}

type FakeSpeech = SpeechClient & {listens: string[]; stops: number; asked: string[]};

/** The shell's speech, answering each listen with the next transcript once the member taps Done. */
function speech(transcripts: (string | null | Error)[], languages = ['en', 'pt-PT']): FakeSpeech {
  let finish: (() => void) | null = null;
  const fake: FakeSpeech = {
    listens: [],
    stops: 0,
    asked: [],
    async available(language) {
      fake.asked.push(language);
      return languages.includes(language);
    },
    listen(language) {
      fake.listens.push(language);
      const next = transcripts.shift() ?? null;
      return new Promise((resolve, reject) => {
        finish = () => next instanceof Error ? reject(next) : resolve(next);
      });
    },
    async stop() {
      fake.stops += 1;
      finish?.();
      finish = null;
    },
  };
  return fake;
}

const flush = () => act(async () => { await new Promise(resolve => setTimeout(resolve, 0)); });
const text = () => (document.body.textContent ?? '').replace(/[\u2068\u2069]/g, '');
const findButton = (label: string) => Array.from(document.querySelectorAll('button')).find(item => item.textContent === label);
const button = (label: string) => {
  const found = findButton(label);
  if (!found) throw new Error(`no button ${label}`);
  return found;
};
const click = async (element: HTMLElement) => { await act(async () => { element.click(); }); await flush(); };
const control = (label: string): HTMLInputElement | HTMLTextAreaElement | HTMLSelectElement => {
  const found = Array.from(document.querySelectorAll('label')).find(item => item.textContent?.startsWith(label));
  const target = found?.htmlFor ? document.getElementById(found.htmlFor) : found?.querySelector('input');
  if (!(target instanceof HTMLInputElement || target instanceof HTMLTextAreaElement || target instanceof HTMLSelectElement)) throw new Error(`no control ${label}`);
  return target;
};
const type = async (label: string, value: string) => {
  const target = control(label);
  const setter = Object.getOwnPropertyDescriptor(Object.getPrototypeOf(target), 'value')?.set;
  await act(async () => { setter?.call(target, value); target.dispatchEvent(new Event('input', {bubbles: true})); });
};

async function open(guided: GuidedCreate, voice: SpeechClient | null, language = 'en-GB') {
  const pt = language.startsWith('pt');
  await act(async () => {
    root.render(<LanguageProvider preferred={[language]}><SpeechContext.Provider value={voice}><GuidedCreateModal client={client(pt)} guided={guided} onClose={() => undefined} onFullForm={() => undefined} onNavigate={() => undefined} /></SpeechContext.Provider></LanguageProvider>);
  });
  // The Portuguese catalogue loads first.
  const ready = () => pt ? text().includes(': passo ') : Boolean(document.querySelector('.guided__progress'));
  for (let index = 0; index < 400 && !ready(); index += 1) await act(async () => { await new Promise(resolve => setTimeout(resolve, 10)); });
  await flush();
}

/** Speaks: taps the microphone, then Done once the phone listens. */
async function speak(speakLabel = 'Speak', doneLabel = 'Done') {
  await click(button(speakLabel));
  await click(button(doneLabel));
}

beforeEach(() => {
  // A fixed clock: Tuesday 22 December 2026, 10:00 on the device.
  vi.useFakeTimers({toFake: ['Date'], now: new Date(2026, 11, 22, 10, 0)});
  container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
  sent = [];
  searched = [];
  checked = [];
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  vi.useRealTimers();
});

describe('the microphone', () => {
  it('is not offered without the shell\'s speech', async () => {
    await open(work(['name']), null);
    expect(findButton('Speak')).toBeUndefined();
    expect(control('Subject')).toBeTruthy();
  });

  it('is not offered for a language the phone cannot recognise on the device', async () => {
    const voice = speech([], ['pt-PT']);
    await open(work(['name']), voice);
    expect(voice.asked).toContain('en');
    expect(findButton('Speak')).toBeUndefined();
  });

  it('is not offered on a step whose fields a voice answer does not read', async () => {
    await open(work(['ex.service:address']), speech([]));
    expect(findButton('Speak')).toBeUndefined();
  });

  it('is offered beside the step\'s first field, named for the step', async () => {
    await open(work(['name', 'ex.service:visit']), speech([]));
    const mic = button('Speak');
    expect(mic.getAttribute('aria-label')).toBe('Answer What\'s needed? by speaking');
    expect(mic.closest('.guided__voice-row')?.querySelector('input')?.id).toBe(control('Subject').id);
  });
});

describe('a voice answer', () => {
  it('fills the step only after the member confirms, and stays editable', async () => {
    const voice = speech(['Boiler pressure is low']);
    await open(work(['name']), voice);
    await click(button('Speak'));
    expect(text()).toContain('Listening on this phone');
    expect(text()).toContain('No audio is recorded or kept');
    await click(button('Done'));
    expect(voice.stops).toBe(1);
    // Heard, shown and editable, but nothing filled yet.
    const heard = control('What you said') as HTMLTextAreaElement;
    expect(heard.value).toBe('Boiler pressure is low');
    expect(control('Subject').value).toBe('');
    await type('What you said', 'Boiler pressure is very low');
    await click(button('Fill in'));
    expect(control('Subject').value).toBe('Boiler pressure is very low');
    expect(text()).toContain('Filled in from what you said: Subject.');
    // Still the member's to change.
    await type('Subject', 'Boiler pressure low, no hot water');
    expect(control('Subject').value).toBe('Boiler pressure low, no hot water');
    // Nothing was saved by speaking.
    expect(sent).toHaveLength(0);
    await click(button('Next'));
    await click(button('Create'));
    expect(sent[0]?.[0]?.values.name).toBe('Boiler pressure low, no hot water');
  });

  it('discards what was heard on Cancel', async () => {
    const voice = speech(['Boiler pressure is low']);
    await open(work(['name']), voice);
    await speak();
    await click(button('Cancel'));
    expect(control('Subject').value).toBe('');
    expect(document.querySelector('textarea')).toBeNull();
    expect(text()).not.toContain('Boiler pressure');
  });

  it('drops a listen cancelled before it ends', async () => {
    const voice = speech(['Boiler pressure is low']);
    await open(work(['name']), voice);
    await click(button('Speak'));
    await click(button('Cancel'));
    expect(voice.stops).toBe(1);
    expect(document.querySelector('textarea')).toBeNull();
    expect(control('Subject').value).toBe('');
    expect(button('Speak')).toBeTruthy();
  });

  it('stops a listen under way when the step is left, so the next step can listen', async () => {
    const voice = speech(['Leak', 'Leak again']);
    await open(work(['name']), voice);
    await click(button('Speak'));
    await type('Subject', 'Boiler');
    // Next while the phone listens: the microphone goes off, the shell is not left busy.
    await click(button('Next'));
    expect(voice.stops).toBe(1);
    await click(button('Back'));
    await speak();
    expect(voice.listens).toHaveLength(2);
    expect((control('What you said') as HTMLTextAreaElement).value).toBe('Leak again');
  });

  it('stops a listen under way when the wizard closes, and only one under way', async () => {
    const voice = speech(['Leak']);
    await open(work(['name']), voice);
    await click(button('Speak'));
    await act(async () => root.render(<></>));
    expect(voice.stops).toBe(1);
  });

  it('does not stop the shell once the listen has ended', async () => {
    const voice = speech(['Leak']);
    await open(work(['name']), voice);
    await speak();
    expect(voice.stops).toBe(1);
    await click(button('Cancel'));
    expect(voice.stops).toBe(1);
    await click(button('Speak'));
    await click(button('Done'));
    await act(async () => root.render(<></>));
    expect(voice.stops).toBe(2);
  });

  it('says why nothing was heard, and listens again', async () => {
    const voice = speech([new SpeechError('denied'), null, 'Leak']);
    await open(work(['name']), voice);
    await speak();
    expect(text()).toContain('Allow them in the phone\'s Settings');
    await click(button('Try again'));
    await click(button('Done'));
    expect(text()).toContain('Nothing was heard');
    await click(button('Try again'));
    await click(button('Done'));
    await click(button('Fill in'));
    expect(control('Subject').value).toBe('Leak');
  });

  it('reads each field type after its name, and leaves what it cannot read', async () => {
    await open(work(['name', 'ex.service:visit', 'ex.service:price', 'ex.service:kind', 'ex.service:email', 'ex.service:urgent', 'ex.service:address']), speech(['Boiler service, visit next Tuesday at ten, price 80 pounds, kind heat pump, email ana at example dot com, urgent yes, address 1 High Street']));
    await speak();
    await click(button('Fill in'));
    expect(control('Subject').value).toBe('Boiler service');
    expect(control('Visit').value).toBe('2026-12-29T10:00');
    expect(control('Price').value).toBe('80');
    expect(control('Kind').value).toBe('heat_pump');
    expect(control('Email').value).toBe('ana@example.com');
    expect((control('Urgent') as HTMLInputElement).checked).toBe(true);
    expect(text()).toContain('Address is not filled in by voice. Enter it yourself.');
    expect((control('Address line 1') as HTMLInputElement).value).toBe('');
    // Each value is checked as a typed one is.
    expect(checked.map(entry => entry.field)).toEqual(expect.arrayContaining(['ex.service:visit', 'ex.service:price', 'ex.service:kind', 'ex.service:email', 'ex.service:urgent']));
  });

  it('never guesses: an unclear value leaves the field as it was and says so', async () => {
    await open(work(['ex.service:visit', 'ex.service:kind']), speech(['sometime soon, kind gas']));
    await type('Visit', '2026-12-23T09:00');
    await speak();
    await click(button('Fill in'));
    expect(control('Visit').value).toBe('2026-12-23T09:00');
    expect(control('Kind').value).toBe('');
    expect(text()).toContain('Visit was left as it was: no date could be read from “sometime soon”.');
    expect(text()).toContain('Kind was left as it was: no option matches “gas”.');
  });

  it('shows a value the field\'s checks refuse with the message a typed one gets, until it is changed', async () => {
    await open(work(['ex.service:price']), speech(['5000 pounds']));
    await speak();
    await click(button('Fill in'));
    expect(control('Price').value).toBe('5000');
    expect(text()).toContain('Prices over 1000 need a quote');
    await type('Price', '500');
    expect(text()).not.toContain('Prices over 1000 need a quote');
  });

  it('searches a pick step with what was said, and the member still picks', async () => {
    await open(withCustomer, speech(['Ana Silva']));
    await speak();
    expect(text()).toContain('Nothing is searched until you tap Search.');
    await click(button('Search'));
    expect((document.querySelector('input[type="search"]') as HTMLInputElement).value).toBe('Ana Silva');
    await act(async () => { await new Promise(resolve => setTimeout(resolve, 300)); });
    expect(searched.at(-1)?.search).toBe('Ana Silva');
    expect(sent).toHaveLength(0);
    await click(Array.from(document.querySelectorAll<HTMLButtonElement>('.guided__result')).find(item => item.textContent?.includes('Ana Silva')) as HTMLButtonElement);
    expect(text()).toContain('Ana Silva');
  });

  it('fills a new record\'s fields in a pick step, its phone checked as typed', async () => {
    await open(withCustomer, speech(['Ana Silva, phone nine one two three four five six seven eight']));
    await click(button('New person'));
    await speak();
    await click(button('Fill in'));
    expect(control('Person name').value).toBe('Ana Silva');
    expect(control('Phone').value).toBe('912345678');
    // The phone checks itself as it shows, as a typed one does: it is not checked twice.
    expect(checked.map(entry => entry.field)).not.toContain('ex.people:phone');
  });
});

describe('a voice answer in European Portuguese', () => {
  it('reads dates, money and options in Portuguese against the device clock', async () => {
    const voice = speech(['Fuga na caldeira, visita amanhã às três e meia, preço doze euros e cinquenta, tipo caldeira, urgente sim']);
    await open(work(['name', 'ex.service:visit', 'ex.service:price', 'ex.service:kind', 'ex.service:urgent']), voice, 'pt-PT');
    expect(voice.asked).toContain('pt-PT');
    const mic = button('Falar');
    expect(mic.getAttribute('aria-label')).toBe('Responder a What\'s needed? a falar');
    await click(mic);
    expect(text()).toContain('A ouvir neste telemóvel');
    await click(button('Concluído'));
    expect(voice.listens).toEqual(['pt-PT']);
    await click(button('Preencher'));
    expect(control('Assunto').value).toBe('Fuga na caldeira');
    expect(control('Visita').value).toBe('2026-12-23T15:30');
    expect(control('Preço').value).toBe('12.5');
    expect(control('Tipo').value).toBe('boiler');
    expect((control('Urgente') as HTMLInputElement).checked).toBe(true);
    expect(text()).toContain('Preenchido a partir do que disse: Assunto, Visita, Preço, Tipo e Urgente.');
  });

  it('says in Portuguese what it could not read', async () => {
    await open(work(['ex.service:visit']), speech(['logo se vê']), 'pt-PT');
    await speak('Falar', 'Concluído');
    await click(button('Preencher'));
    expect(control('Visita').value).toBe('');
    expect(text()).toContain('Visita ficou como estava: não foi possível ler uma data em “logo se vê”.');
  });

  it('discards what was heard on Cancelar', async () => {
    await open(work(['name']), speech(['Fuga na caldeira']), 'pt-PT');
    await speak('Falar', 'Concluído');
    await click(button('Cancelar'));
    expect(control('Assunto').value).toBe('');
  });
});

describe('the member\'s date order', () => {
  it('follows the locale', () => {
    expect(dayFirst('pt-PT')).toBe(true);
    expect(dayFirst('en-GB')).toBe(true);
    expect(dayFirst('en-US')).toBe(false);
  });
});
