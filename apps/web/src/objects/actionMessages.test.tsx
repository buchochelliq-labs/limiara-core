// @vitest-environment happy-dom
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, describe, expect, it, vi} from 'vitest';
import {LanguageProvider} from '../i18n';
import {ActionMessages, defaultMessage} from './ActionMessages';
import {actionMessageFromApi, createObjectsApiClient, ObjectsApiError, type ActionMessageTemplate, type ObjectDescription} from './api';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root | undefined;
let container: HTMLDivElement | undefined;

afterEach(() => {
  vi.restoreAllMocks();
  act(() => root?.unmount());
  container?.remove();
  root = undefined;
  container = undefined;
});

const visit = {apiName: 'platform.fieldservice:visit', label: 'Visit'} as ObjectDescription;
const english = 'Hi[[ {{record.job.client_name|first_word}}]][[, this is {{member.first_name}}]][[ from {{workspace.name}}]]. I am on my way.';
const portuguese = 'Olá[[ {{record.job.client_name|first_word}}]][[, daqui fala {{member.first_name}}]][[, da {{workspace.name}}]]. Estou a caminho.';
const template = (changes: Partial<ActionMessageTemplate> = {}): ActionMessageTemplate => ({
  action: 'on_my_way', label: 'On my way', version: 2, body: null, defaults: {en: english, 'pt-PT': portuguese},
  mergeFields: [
    {token: '{{member.first_name}}', kind: 'member_first_name', label: null, via: null},
    {token: '{{workspace.name}}', kind: 'workspace_name', label: null, via: null},
    {token: '{{record.name}}', kind: 'field', label: 'Title', via: null},
    {token: '{{record.job.client_name}}', kind: 'field', label: 'Client name', via: 'Job'},
  ],
  maxTemplateLength: 500, maxLength: 300, canEdit: true, stale: [], mergeFieldsTruncated: false, ...changes,
});
type Client = Parameters<typeof ActionMessages>[0]['client'];
const settle = async () => { await act(async () => { await new Promise(resolve => setTimeout(resolve, 0)); }); };
const plain = (text: string | null | undefined) => (text ?? '').replace(/[\u2068\u2069]/g, '');

async function mount(client: Client, preferred: string[] = ['en-GB'], waitFor = 'Messages') {
  container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
  await act(async () => { root?.render(<LanguageProvider preferred={preferred}><ActionMessages client={client} object={visit} /></LanguageProvider>); });
  for (let index = 0; index < 400 && waitFor && !container.textContent?.includes(waitFor); index += 1) await act(async () => { await new Promise(resolve => setTimeout(resolve, 25)); });
  await settle();
}
const area = () => container?.querySelector<HTMLTextAreaElement>('textarea');
const button = (label: string) => Array.from(container?.querySelectorAll<HTMLButtonElement>('button') ?? []).find(found => found.textContent === label);
const type = async (text: string) => {
  const element = area();
  if (!element) throw new Error('no textarea');
  await act(async () => {
    Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value')?.set?.call(element, text);
    element.dispatchEvent(new Event('input', {bubbles: true}));
  });
};
const error = () => container?.querySelector('[role="alert"]');

describe('the message template editor (ADR 0041 §9)', () => {
  it('shows the plugin\'s text under a label, with its limit and the details it may hold', async () => {
    await mount({actionMessages: vi.fn(async () => [template()]), updateActionMessage: vi.fn()});
    const text = area();
    expect(text?.value).toBe(english);
    expect(plain(container?.querySelector(`label[for="${text?.id}"]`)?.textContent)).toBe('Message for On my way');
    const described = (text?.getAttribute('aria-describedby') ?? '').split(' ').map(id => plain(document.getElementById(id)?.textContent));
    expect(described[0]).toBe('Plain text, cut to 300 characters once the details are filled in. A detail the member cannot see is left out of their message.');
    expect(described[1]).toBe(`${english.length} of 500 characters, ${500 - english.length} left · Using the app's text`);
    expect(text?.getAttribute('aria-invalid')).toBeNull();
    // Each detail reads as what it is, with what is written beside it.
    const chips = Array.from(container?.querySelectorAll('.action-message__chips button') ?? []);
    expect(chips.map(found => plain(found.querySelector('.action-message__chip-label')?.textContent))).toEqual(['Member\'s first name', 'Workspace name', 'Title', 'Job: Client name']);
    expect(chips.map(found => found.querySelector('code')?.textContent)).toEqual(['{{member.first_name}}', '{{workspace.name}}', '{{record.name}}', '{{record.job.client_name}}']);
    expect(chips.every(found => found.classList.contains('action-message__chip'))).toBe(true);
    // One text serves everyone, and the editor says so.
    expect(plain(container?.textContent)).toContain('One text serves every member, whatever language they use. Write it in the language of the people you message.');
    // A client that writes no preview shows none.
    expect(container?.querySelector('.action-message__preview')).toBeNull();
    // Nothing to save until the text changes, and nothing to go back to.
    expect(button('Save message')?.getAttribute('aria-disabled')).toBe('true');
    expect(button('Use the app\'s text')).toBeUndefined();
    expect(container?.querySelector('h2')?.textContent).toBe('Messages');
  });

  it('adds a detail where the cursor is, and saves the workspace\'s own text', async () => {
    const saved = template({version: 3, body: 'Near you, {{workspace.name}}'});
    const updateActionMessage = vi.fn(async () => saved);
    await mount({actionMessages: vi.fn(async () => [template()]), updateActionMessage});
    await type('Near you, ');
    await act(async () => { Array.from(container?.querySelectorAll<HTMLButtonElement>('.action-message__chips button') ?? [])[1]?.click(); });
    expect(area()?.value).toBe('Near you, {{workspace.name}}');
    await act(async () => { button('Save message')?.click(); });
    await settle();
    expect(updateActionMessage).toHaveBeenCalledWith(visit.apiName, 'on_my_way', 2, 'Near you, {{workspace.name}}');
    expect(container?.querySelector('[role="status"]')?.textContent).toBe('Message saved.');
    expect(plain(container?.textContent)).toContain('Using your workspace\'s text');
    // Back to the plugin's text.
    updateActionMessage.mockResolvedValueOnce(template({version: 4}));
    await act(async () => { button('Use the app\'s text')?.click(); });
    await settle();
    expect(updateActionMessage).toHaveBeenLastCalledWith(visit.apiName, 'on_my_way', 3, null);
    expect(area()?.value).toBe(english);
    expect(container?.querySelector('[role="status"]')?.textContent).toBe('Now using the app\'s text.');
  });

  it('shows what the engine refused on the field, and keeps the text', async () => {
    const refuse = (code: string) => new ObjectsApiError('invalid', 'validation.failed', [{field: 'body', code, detail: 'detail'}]);
    const updateActionMessage = vi.fn(async (): Promise<ActionMessageTemplate> => { throw refuse('quick_actions.message_field_unknown'); });
    await mount({actionMessages: vi.fn(async () => [template()]), updateActionMessage});
    await type('Hi {{member.password}}');
    await act(async () => { button('Save message')?.click(); });
    await settle();
    expect(error()?.textContent).toBe('This message was not saved. It uses a detail that is not available; add details from the list only.');
    expect(area()?.getAttribute('aria-invalid')).toBe('true');
    expect(area()?.getAttribute('aria-describedby')).toContain(error()?.id ?? 'none');
    expect(area()?.value).toBe('Hi {{member.password}}');
    // Typing clears it.
    await type('Hi {{member.first_name');
    expect(error()).toBeNull();
    updateActionMessage.mockRejectedValueOnce(refuse('quick_actions.message_template_invalid'));
    await act(async () => { button('Save message')?.click(); });
    await settle();
    expect(error()?.textContent).toBe('This message was not saved. Write one paragraph of plain text, and add details from the list only.');
    updateActionMessage.mockRejectedValueOnce(new ObjectsApiError('denied'));
    await act(async () => { button('Save message')?.click(); });
    await settle();
    expect(error()?.textContent).toBe('Only someone who manages the workspace\'s objects can change this message.');
    updateActionMessage.mockRejectedValueOnce(new ObjectsApiError('unavailable'));
    await act(async () => { button('Save message')?.click(); });
    await settle();
    expect(error()?.textContent).toBe('The message could not be saved. Try again in a moment.');
  });

  it('refuses a text that is too long before it is sent, and reads a stale one again', async () => {
    const actionMessages = vi.fn(async () => [template()]);
    const updateActionMessage = vi.fn(async (): Promise<ActionMessageTemplate> => { throw new ObjectsApiError('conflict'); });
    await mount({actionMessages, updateActionMessage});
    await type('x'.repeat(501));
    expect(plain(error()?.textContent)).toBe('Shorten the message to 500 characters.');
    expect(button('Save message')?.getAttribute('aria-disabled')).toBe('true');
    await type('   ');
    expect(button('Save message')?.getAttribute('aria-disabled')).toBe('true');
    await type('Ours');
    await act(async () => { button('Save message')?.click(); });
    await settle();
    expect(updateActionMessage).toHaveBeenCalledTimes(1);
    expect(actionMessages).toHaveBeenCalledTimes(2);
  });

  const previewed = () => container?.querySelector('.action-message__preview-text');
  const waitForPreview = async (text: string) => {
    for (let index = 0; index < 100 && !previewed()?.textContent?.includes(text); index += 1) await act(async () => { await new Promise(resolve => setTimeout(resolve, 25)); });
  };

  it('shows the preview the engine writes, as inert text, and counts what is left as it is typed', async () => {
    const previewActionMessage = vi.fn(async (_object: string, _action: string, body: string) => body.includes('<b>') ? '<b>Hi</b> Ada<img src=x onerror=alert(1)> ‹Title›' : 'Hi ‹Client name›, this is Ada from Tuga. I am on my way.');
    await mount({actionMessages: vi.fn(async () => [template()]), updateActionMessage: vi.fn(), previewActionMessage});
    // The saved text is previewed as it opens: the engine's writing, not a copy of its rules here.
    await waitForPreview('I am on my way.');
    expect(previewActionMessage).toHaveBeenCalledWith('platform.fieldservice:visit', 'on_my_way', english, expect.anything());
    expect(plain(previewed()?.textContent)).toBe('Hi ‹Client name›, this is Ada from Tuga. I am on my way.');
    await type('<b>Hi</b> {{ member.first_name }}<img src=x onerror=alert(1)> {{record.name|first_word}}');
    await waitForPreview('<b>Hi</b>');
    expect(previewActionMessage).toHaveBeenLastCalledWith('platform.fieldservice:visit', 'on_my_way', '<b>Hi</b> {{ member.first_name }}<img src=x onerror=alert(1)> {{record.name|first_word}}', expect.anything());
    expect(previewed()?.children.length).toBe(0);
    expect(plain(previewed()?.textContent)).toBe('<b>Hi</b> Ada<img src=x onerror=alert(1)> ‹Title›');
    // The preview is a captioned figure.
    expect(previewed()?.closest('figure')?.querySelector('figcaption')?.textContent).toBe('Preview with your own name and workspace, and sample record details');
    const text = area();
    const count = (text?.getAttribute('aria-describedby') ?? '').split(' ').map(id => plain(document.getElementById(id)?.textContent))[1];
    expect(count).toBe(`${text?.value.length} of 500 characters, ${500 - (text?.value.length ?? 0)} left · Using the app's text`);
  });

  it('says what the engine would refuse where the preview would be, before anything is saved', async () => {
    const previewActionMessage = vi.fn(async (_object: string, _action: string, body: string) => {
      if (body.includes('{{record.secret}}')) throw new ObjectsApiError('invalid', 'validation.failed', [{field: 'body', code: 'quick_actions.message_field_unknown', detail: 'd'}]);
      return body;
    });
    const updateActionMessage = vi.fn();
    await mount({actionMessages: vi.fn(async () => [template()]), updateActionMessage, previewActionMessage});
    await type('Hi {{record.secret}}');
    await waitForPreview('not available');
    expect(plain(previewed()?.textContent)).toBe('This text cannot be saved as it is. It uses a detail that is not available; add details from the list only.');
    // A line break is flagged as it is typed, with its own message, and is never sent.
    previewActionMessage.mockClear();
    await type('Line one\nLine two');
    await settle();
    expect(plain(error()?.textContent)).toBe('Write the message as one paragraph: remove the line break.');
    expect(area()?.getAttribute('aria-invalid')).toBe('true');
    await new Promise(resolve => setTimeout(resolve, 400));
    expect(previewActionMessage).not.toHaveBeenCalled();
    const form = container?.querySelector('form');
    await act(async () => { form?.dispatchEvent(new Event('submit', {bubbles: true, cancelable: true})); });
    expect(updateActionMessage).not.toHaveBeenCalled();
    expect(button('Save message')?.getAttribute('aria-disabled')).toBe('true');
  });

  it('says when a text would prepare no message, where the preview would be', async () => {
    const previewActionMessage = vi.fn(async () => null);
    await mount({actionMessages: vi.fn(async () => [template()]), updateActionMessage: vi.fn(), previewActionMessage});
    await type('[[, {{member.first_name}}]]');
    await waitForPreview('No message');
    expect(plain(previewed()?.textContent)).toBe('No message would be prepared: with these details the text comes out empty.');
  });

  it('shows the app\'s current text beneath a workspace\'s own, so a changed default is seen', async () => {
    await mount({actionMessages: vi.fn(async () => [template({body: 'Ours {{workspace.name}}'})]), updateActionMessage: vi.fn()});
    const current = container?.querySelector('.action-message__default');
    expect(current?.querySelector('figcaption')?.textContent).toBe('The app\'s current text');
    expect(current?.querySelector('p')?.textContent).toBe(english);
    act(() => root?.unmount());
    container?.remove();
    // A workspace using the app's text sees it once, in the field.
    await mount({actionMessages: vi.fn(async () => [template()]), updateActionMessage: vi.fn()});
    expect(container?.querySelector('.action-message__default')).toBeNull();
  });

  it('shows who may not change the text a permission-denied state, and no Save', async () => {
    const updateActionMessage = vi.fn();
    await mount({actionMessages: vi.fn(async () => [template({canEdit: false, body: 'Ours {{workspace.name}}'})]), updateActionMessage});
    expect(container?.querySelector('.ui-alert')?.textContent).toBe('Only someone who manages the workspace\'s objects can change this message.');
    expect(area()).toBeNull();
    expect(button('Save message')).toBeUndefined();
    expect(button('Use the app\'s text')).toBeUndefined();
    expect(container?.querySelectorAll('.action-message__chips button').length).toBe(0);
    // They still read the text as it is.
    expect(container?.querySelector('.action-message__read')?.textContent).toBe('Ours {{workspace.name}}');
    expect(updateActionMessage).not.toHaveBeenCalled();
  });

  it('flags a detail that is no longer available, and says when not every detail is listed', async () => {
    await mount({actionMessages: vi.fn(async () => [template({body: 'Hi {{record.old}}', stale: ['{{record.old}}'], mergeFieldsTruncated: true})]), updateActionMessage: vi.fn()});
    expect(container?.querySelector('.action-message__stale')?.getAttribute('role')).toBe('status');
    expect(plain(container?.querySelector('.action-message__stale')?.textContent)).toBe('This message uses a detail that is no longer available: {{record.old}}. It is left out of the message until the text is changed.');
    expect(plain(container?.querySelector('.action-message__more')?.textContent)).toBe('Not every detail is listed here. Any other can be typed in the same form, such as {{record.field}}.');
  });

  it('has loading, permission-denied and failed states, and shows nothing when there are no messages', async () => {
    let answer: (templates: ActionMessageTemplate[]) => void = () => undefined;
    await mount({actionMessages: vi.fn(() => new Promise<ActionMessageTemplate[]>(resolve => { answer = resolve; })), updateActionMessage: vi.fn()});
    expect(container?.querySelector('.ui-skeleton')?.getAttribute('aria-label')).toBe('Loading messages');
    await act(async () => { answer([]); });
    expect(container?.textContent).toBe('');
    act(() => root?.unmount());
    container?.remove();

    await mount({actionMessages: vi.fn(async () => { throw new ObjectsApiError('denied'); }), updateActionMessage: vi.fn()});
    expect(container?.querySelector('.ui-alert')?.textContent).toBe('You do not have permission to change these messages.');
    expect(area()).toBeNull();
    act(() => root?.unmount());
    container?.remove();

    const actionMessages = vi.fn(async (): Promise<ActionMessageTemplate[]> => { throw new ObjectsApiError('unavailable'); });
    await mount({actionMessages, updateActionMessage: vi.fn()});
    expect(container?.querySelector('[role="alert"]')?.textContent).toBe('Messages could not be loaded' + 'Try again in a moment.');
    actionMessages.mockResolvedValueOnce([template()]);
    await act(async () => { button('Try again')?.click(); });
    await settle();
    expect(area()?.value).toBe(english);
    act(() => root?.unmount());
    container?.remove();

    // A server without the route has no messages to show.
    await mount({actionMessages: vi.fn(async () => { throw new ObjectsApiError('missing'); }), updateActionMessage: vi.fn()}, ['en-GB'], '');
    expect(container?.textContent).toBe('');
  });

  it('reads in European Portuguese, from the Portuguese text', async () => {
    const updateActionMessage = vi.fn(async (): Promise<ActionMessageTemplate> => { throw new ObjectsApiError('invalid', 'validation.failed', [{field: 'body', code: 'quick_actions.message_field_unknown', detail: 'd'}]); });
    await mount({actionMessages: vi.fn(async () => [template()]), updateActionMessage}, ['pt-PT'], 'Mensagens');
    expect(area()?.value).toBe(portuguese);
    expect(plain(container?.querySelector(`label[for="${area()?.id}"]`)?.textContent)).toBe('Mensagem de “On my way”');
    expect(Array.from(container?.querySelectorAll('.action-message__chips .action-message__chip-label') ?? []).map(found => plain(found.textContent)).slice(0, 2)).toEqual(['Primeiro nome do membro', 'Nome do espaço de trabalho']);
    expect(plain(container?.textContent)).toContain('A usar o texto da aplicação');
    await type('Olá {{member.password}}');
    await act(async () => { button('Guardar mensagem')?.click(); });
    await settle();
    expect(error()?.textContent).toBe('A mensagem não foi guardada. Usa um dado que não está disponível; adicione apenas dados da lista.');
    act(() => root?.unmount());
    container?.remove();
    await mount({actionMessages: vi.fn(async () => { throw new ObjectsApiError('denied'); }), updateActionMessage: vi.fn()}, ['pt-PT'], 'Mensagens');
    expect(container?.querySelector('.ui-alert')?.textContent).toBe('Não tem permissão para alterar estas mensagens.');
  });

  it('chooses the plugin\'s text by language', () => {
    expect(defaultMessage(template(), 'pt-PT')).toBe(portuguese);
    expect(defaultMessage(template(), 'pt')).toBe(portuguese);
    expect(defaultMessage(template(), 'pt-BR')).toBe(portuguese);
    expect(defaultMessage(template(), 'fr')).toBe(english);
    expect(defaultMessage(template({defaults: {}}), 'en')).toBe('');
  });
});

describe('the message template routes', () => {
  it('reads templates and saves one through the object\'s action-messages', async () => {
    const api = {action: {name: 'on_my_way', label: 'On my way', version: 2, message: {to: ['job.client_phone'], defaults: {en: english}, body: null}}, merge_fields: [{token: '{{member.name}}', kind: 'member_name', label: null, via: null}, {token: '{{x}}', kind: 'other'}], max_template_length: 500, max_length: 300};
    const calls: {url: string; method: string; body: unknown}[] = [];
    const fetcher = vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
      calls.push({url: String(url), method: init?.method ?? 'GET', body: init?.body ? JSON.parse(String(init.body)) : undefined});
      return new Response(JSON.stringify(init?.method === 'PUT' ? {...api, action: {...api.action, version: 3, message: {...api.action.message, body: 'Ours'}}} : {data: [api, {action: {name: 'x'}}]}), {status: 200, headers: {'content-type': 'application/json'}});
    });
    const client = createObjectsApiClient('ws 1', fetcher as typeof fetch);
    const listed = await client.actionMessages?.('platform.fieldservice:visit');
    expect(listed).toEqual([{action: 'on_my_way', label: 'On my way', version: 2, body: null, defaults: {en: english}, mergeFields: [{token: '{{member.name}}', kind: 'member_name', label: null, via: null}], maxTemplateLength: 500, maxLength: 300, canEdit: true, stale: [], mergeFieldsTruncated: false}]);
    expect(actionMessageFromApi({...api, can_edit: false, stale: ['{{record.old}}', 7], merge_fields_truncated: true})).toMatchObject({canEdit: false, stale: ['{{record.old}}'], mergeFieldsTruncated: true});
    const saved = await client.updateActionMessage?.('platform.fieldservice:visit', 'on_my_way', 2, 'Ours');
    expect(saved?.body).toBe('Ours');
    expect(calls).toEqual([
      {url: '/api/v1/workspaces/ws%201/objects/platform.fieldservice%3Avisit/action-messages', method: 'GET', body: undefined},
      {url: '/api/v1/workspaces/ws%201/objects/platform.fieldservice%3Avisit/action-messages/on_my_way', method: 'PUT', body: {expected_version: 2, body: 'Ours'}},
    ]);
    expect(actionMessageFromApi({action: {name: 'a', label: 'A', version: 1, message: null}})).toBeNull();
  });

  it('reads the engine\'s preview: a text, that none would be prepared, or an error for anything else', async () => {
    const answering = (answer: unknown) => createObjectsApiClient('ws', (vi.fn(async () => new Response(JSON.stringify(answer), {status: 200, headers: {'content-type': 'application/json'}}))) as typeof fetch);
    expect(await answering({status: 'ready', text: 'Hi Ada'}).previewActionMessage?.('o', 'a', 'Hi')).toBe('Hi Ada');
    expect(await answering({status: 'unprepared'}).previewActionMessage?.('o', 'a', 'Hi')).toBeNull();
    for (const odd of [{}, {text: 'Hi'}, {status: 'ready'}, {status: 'ready', text: 7}, {status: 'sent', text: 'Hi'}]) {
      await expect(answering(odd).previewActionMessage?.('o', 'a', 'Hi')).rejects.toBeInstanceOf(ObjectsApiError);
    }
  });
});
