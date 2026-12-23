import { expect, it } from 'vitest';
import { StoredWireError } from '../src/index.js';

it('uses a fixed message for a wire error without including remote details', () => {
  const createError = StoredWireError as new (code: 'unsupported', remoteDetails: string) => StoredWireError;
  const error = new createError('unsupported', 'untrusted token');
  expect(error).toBeInstanceOf(Error);
  expect(error).toMatchObject({ name: 'StoredWireError', code: 'unsupported', message: 'This Felan install does not support stored sessions.' });
});
