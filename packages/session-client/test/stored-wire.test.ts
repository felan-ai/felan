import { expect, it } from 'vitest';
import { StoredWireError } from '../src/index.js';

it('has a fixed message for each code that a refusal worded by Felan can replace', () => {
  const error = new StoredWireError('unsupported');
  expect(error).toBeInstanceOf(Error);
  expect(error).toMatchObject({ name: 'StoredWireError', code: 'unsupported', message: 'This Felan install does not support stored sessions.' });
  expect(new StoredWireError('unsupported', '').message).toBe(error.message);
  expect(new StoredWireError('limit_reached', 'Cloud minutes for this month are used up.').message).toBe('Cloud minutes for this month are used up.');
});
