// @vitest-environment happy-dom
import {act, createElement} from 'react';
import {createRoot} from 'react-dom/client';
import {expect, it, vi} from 'vitest';
import {LanguageProvider, loadMessages} from '../i18n';
import {fieldTypes, formatValue, type ObjectField, type ObjectDescription} from './api';
import {captureScreens, fileFieldTypes, holdsFiles} from './files/capture';
import {editableFields} from './formValues';

// The engine refuses these types until backups carry their files (ADR 0055,
// slices 4 and 5); the Object Manager must not offer what it would refuse.
it('offers no field type that holds files', () => {
  const offered: string[] = fieldTypes.map(type => type.value);
  expect(offered).toContain('text');
  for (const type of ['photos', 'signature']) expect(offered).not.toContain(type);
});

// A draft keeps what a form holds, so a form that shows none of these can
// neither save an old list over new photos nor keep a signer's name.
it('shows no field that holds files in a form', () => {
  const fields = ['text', 'photos', 'signature'].map(type => ({apiName: `custom:${type}`, type, access: {read: true, edit: true}}));
  const object = {fields} as unknown as ObjectDescription;
  expect(editableFields(object).map(field => field.apiName)).toEqual(['custom:text']);
});

// Only a build that shows their screens offers them, and a release build shows none.
it('offers them beside the others in a build that shows their screens', () => {
  expect(captureScreens).toBe(true);
  expect(fileFieldTypes.map(type => type.value)).toEqual(['photos', 'signature']);
  expect(fileFieldTypes.every(type => holdsFiles(type.value))).toBe(true);
  expect(fieldTypes.some(type => holdsFiles(type.value))).toBe(false);
});

it('says in a list or in history how many photos and who signed, never an id', () => {
  const text = (type: 'photos' | 'signature', value: unknown) => formatValue({type} as ObjectField, value);
  expect(text('photos', [{id: 'x'}])).toBe('1 photo');
  expect(text('photos', [])).toBe('');
  expect(text('photos', {added: [{id: 'x', sha256: 'y'}], removed: [{id: 'z', sha256: 'y'}, {id: 'w', sha256: 'y'}], captions: [{id: 'v'}]})).toBe('1 photo added, 2 photos removed, 1 caption changed');
  expect(text('photos', {captions: [{id: 'v'}, {id: 'w'}], order: ['w', 'v']})).toBe('2 captions changed, order changed');
  expect(text('signature', {id: 'x', signer: 'João Ferreira'})).toBe('João Ferreira');
  expect(text('signature', 7)).toBe('');
});

it('says it in the member’s language', async () => {
  (globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;
  await loadMessages('pt');
  const root = createRoot(document.createElement('div'));
  await act(async () => { root.render(createElement(LanguageProvider, {preferred: ['pt-PT'], children: null})); });
  const text = (value: unknown) => formatValue({type: 'photos'} as ObjectField, value);
  await vi.waitFor(async () => { await act(async () => undefined); expect(text([{id: 'x'}])).toBe('1 fotografia'); });
  expect(text({added: [{id: 'x'}, {id: 'y'}], removed: [{id: 'z'}], captions: [{id: 'v'}], order: ['y', 'x']})).toBe('2 fotografias adicionadas, 1 fotografia removida, 1 legenda alterada, ordem alterada');
  await act(async () => { root.unmount(); });
});
