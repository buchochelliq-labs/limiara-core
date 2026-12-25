import {expect, it} from 'vitest';
import {fieldTypes, type ObjectDescription} from './api';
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
