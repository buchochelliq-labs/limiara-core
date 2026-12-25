// @vitest-environment happy-dom
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it, vi} from 'vitest';
import {LanguageProvider} from '../i18n';
import {createFixtureObjectsClient, ObjectsApiError, type CheckedValue, type ObjectsClient} from './api';
import {issueMessage, Issues} from './issues';
import {PHONE_CHECK_DELAY_MS, PhoneInput, worthChecking} from './PhoneInput';
import {RecordForm} from './ObjectPages';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

let container: HTMLDivElement;
let root: Root;
beforeEach(() => {
  localStorage.clear();
  container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
});
afterEach(() => {
  act(() => root.unmount());
  container.remove();
  vi.useRealTimers();
});

const status = () => container.querySelector('[role="status"]');
/** The status as read, without the isolation marks around a value in a message. */
const said = () => status()?.textContent?.replace(/[\u2068\u2069]/g, '');
const input = () => container.querySelector('input');

/** A client whose check answers as `answer` says, recording each call's signal. */
function checking(answer: (value: unknown) => Promise<CheckedValue>) {
  const calls: {value: unknown; signal?: AbortSignal}[] = [];
  const client: Pick<ObjectsClient, 'checkValue'> = {
    checkValue: (_object, _field, value, signal) => {
      calls.push({value, signal});
      return answer(value);
    },
  };
  return {client, calls};
}

function show(client: Pick<ObjectsClient, 'checkValue'>, value: string, error?: string) {
  act(() => root.render(<PhoneInput client={client} objectApiName="custom:client" field="custom:phone" label="Phone" value={value} error={error} onChange={() => undefined} />));
}

async function pause(ms = PHONE_CHECK_DELAY_MS) {
  await act(async () => { await vi.advanceTimersByTimeAsync(ms); });
}

describe('checking a phone number as it is typed', () => {
  it('waits for a pause and enough digits, then shows the kind and international form', async () => {
    vi.useFakeTimers();
    let resolve: (value: CheckedValue) => void = () => undefined;
    const {client, calls} = checking(() => new Promise(done => { resolve = done; }));
    show(client, '91');
    await pause();
    expect(calls).toEqual([]);
    expect(worthChecking('9 1')).toBe(false);
    expect(worthChecking('+351')).toBe(true);

    show(client, '912345678');
    await pause(PHONE_CHECK_DELAY_MS - 1);
    expect(calls).toEqual([]);
    await pause(1);
    expect(calls.map(call => call.value)).toEqual(['912345678']);
    // The answer's region is polite, and announces the check while it runs.
    expect(status()?.getAttribute('aria-live')).toBe('polite');
    expect(status()?.textContent).toBe('Checking the number…');
    expect(input()?.getAttribute('aria-describedby')).toContain(status()?.id ?? 'none');

    await act(async () => { resolve({value: '+351 912 345 678', phone: {kind: 'mobile', country: 'PT'}}); });
    expect(said()).toBe('Mobile · +351 912 345 678');
    expect(input()?.getAttribute('aria-invalid')).toBeNull();
  });

  it('abandons a check the member typed past', async () => {
    vi.useFakeTimers();
    const {client, calls} = checking(value => value === '213 456 789'
      ? Promise.resolve({value: '+351 21 345 6789', phone: {kind: 'landline', country: 'PT'}})
      : new Promise<CheckedValue>(() => undefined));
    show(client, '213 456');
    await pause();
    show(client, '213 456 789');
    expect(calls[0]?.signal?.aborted).toBe(true);
    await pause();
    expect(calls[1]?.signal?.aborted).toBe(false);
    expect(said()).toBe('Landline · +351 21 345 6789');
    // The number keeps its own direction inside the message.
    expect(status()?.textContent).toContain('\u2068+351 21 345 6789\u2069');
  });

  it('shows a problem as a hint in the member’s words, without stopping the typing', async () => {
    vi.useFakeTimers();
    const {client} = checking(() => Promise.reject(new ObjectsApiError('invalid', 'validation.failed', [{field: 'custom:phone', code: 'records.phone_country_code_needed', detail: 'start the number with + and its country code'}])));
    show(client, '912345678');
    await pause();
    expect(status()?.textContent).toBe('Start the number with + and its country code, such as +351 912 345 678.');
    expect(status()?.className).toContain('ui-field__error');
    expect(input()?.getAttribute('aria-invalid')).toBe('true');
    expect(input()?.disabled).toBe(false);
    expect(input()?.readOnly).toBe(false);
    // The save's own error takes the field's place.
    show(client, '912345678', 'Saved error');
    expect(status()?.textContent).toBe('');
    expect(container.textContent).toContain('Saved error');
  });

  it('shows nothing extra when the check cannot be made', async () => {
    vi.useFakeTimers();
    for (const reason of [new ObjectsApiError('unavailable'), new ObjectsApiError('denied', 'auth.permission_denied'), new TypeError('offline')]) {
      const {client} = checking(() => Promise.reject(reason));
      show(client, `91234567${reason.message.length % 10}`);
      await pause();
      expect(status()?.textContent).toBe('');
      expect(input()?.getAttribute('aria-invalid')).toBeNull();
    }
  });
});

describe('validation issues in the member’s language', () => {
  const t = (id: string) => `«${id}»`;

  it('words the codes the shell knows and keeps the server’s detail for the rest', () => {
    expect(issueMessage({field: 'custom:phone', code: 'records.phone_invalid', detail: 'enter a phone number'}, t)).toBe('«issue.records.phone_invalid»');
    expect(issueMessage({field: 'custom:email', code: 'records.email_invalid', detail: 'x'}, t)).toBe('«issue.records.email_invalid»');
    expect(issueMessage({field: 'custom:site', code: 'records.url_invalid', detail: 'x'}, t)).toBe('«issue.records.url_invalid»');
    expect(issueMessage({field: 'record', code: 'rules.failed', detail: 'Close date is needed to win'}, t)).toBe('Close date is needed to win');
    // A code that happens to name an object's own property is not a known code.
    expect(issueMessage({field: 'x', code: 'toString', detail: 'as sent'}, t)).toBe('as sent');
  });

  it('lists issues in Portuguese for a member who reads it', async () => {
    await act(async () => root.render(<LanguageProvider preferred={['pt-PT']}><Issues issues={[
      {field: 'custom:phone', code: 'records.phone_invalid', detail: 'enter a phone number that exists in its country'},
      {field: 'custom:email', code: 'records.email_invalid', detail: 'enter an email address'},
      {field: 'record', code: 'rules.failed', detail: 'A regra falhou'},
    ]} /></LanguageProvider>));
    for (let index = 0; index < 400 && !container.textContent?.includes('Introduza'); index += 1) await act(async () => { await new Promise(resolve => setTimeout(resolve, 25)); });
    expect(container.textContent).toContain('custom:phone: Introduza um número de telefone que exista no respetivo país');
    expect(container.textContent).toContain('custom:email: Introduza um endereço de e-mail como nome@exemplo.com.');
    expect(container.textContent).toContain('record: A regra falhou');
  });
});

describe('the fixture client’s check', () => {
  it('imitates the server for phone, email and web address fields', async () => {
    const client = createFixtureObjectsClient();
    await client.createField('custom:project', {name: 'phone', label: 'Phone', field_type: 'phone'});
    await client.createField('custom:project', {name: 'email', label: 'Email', field_type: 'email'});
    expect(await client.checkValue('custom:project', 'custom:phone', '912 345 678')).toEqual({value: '+351 912 345 678', phone: {kind: 'mobile', country: 'PT'}});
    expect(await client.checkValue('custom:project', 'custom:phone', '213456789')).toEqual({value: '+351 213 456 789', phone: {kind: 'landline', country: 'PT'}});
    expect(await client.checkValue('custom:project', 'custom:phone', ' ')).toEqual({value: null, phone: null});
    await expect(client.checkValue('custom:project', 'custom:phone', '123')).rejects.toMatchObject({reason: 'invalid', issues: [{code: 'records.phone_invalid'}]});
    await expect(client.checkValue('custom:project', 'custom:email', 'nobody')).rejects.toMatchObject({issues: [{code: 'records.email_invalid'}]});
    await expect(client.checkValue('custom:project', 'custom:nothing', '1')).rejects.toMatchObject({issues: [{code: 'records.field_unknown'}]});
  });
});

describe('the record form’s phone fields', () => {
  it('use the checked phone input', async () => {
    const client = createFixtureObjectsClient();
    await client.createField('custom:project', {name: 'phone', label: 'Phone', field_type: 'phone'});
    const project = await client.describe('custom:project');
    act(() => root.render(<RecordForm client={client} object={project} onCancel={() => undefined} onSaved={() => undefined} />));
    const phone = [...container.querySelectorAll('input')].find(item => item.type === 'tel');
    expect(phone).toBeDefined();
    expect(phone?.getAttribute('aria-describedby')).toContain(container.querySelector('.object-phone [role="status"]')?.id ?? 'none');
  });
});
