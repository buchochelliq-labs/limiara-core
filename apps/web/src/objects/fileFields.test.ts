import {expect, it} from 'vitest';
import {fieldTypes} from './api';

// The engine refuses these types until backups carry their files (ADR 0055,
// slices 4 and 5); the Object Manager must not offer what it would refuse.
it('offers no field type that holds files', () => {
  const offered: string[] = fieldTypes.map(type => type.value);
  expect(offered).toContain('text');
  for (const type of ['photos', 'signature']) expect(offered).not.toContain(type);
});
