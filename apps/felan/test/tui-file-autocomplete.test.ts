import childProcess from 'node:child_process';
import { EventEmitter } from 'node:events';
import fs from 'node:fs/promises';
import { syncBuiltinESMExports } from 'node:module';
import { PassThrough } from 'node:stream';
import { afterEach, expect, it, vi } from 'vitest';
import { fallbackFileSuggestions } from '../src/tui/file-autocomplete.js';

afterEach(() => {
  vi.restoreAllMocks();
  vi.useRealTimers();
  syncBuiltinESMExports();
});

function mockGit() {
  const child = Object.assign(new EventEmitter(), { stdout: new PassThrough(), kill: vi.fn() });
  vi.spyOn(childProcess, 'spawn').mockReturnValue(child as unknown as ReturnType<typeof childProcess.spawn>);
  syncBuiltinESMExports();
  return child;
}

it('bounds git entries and retains filename ranking and the result limit', async () => {
  const child = mockGit();
  const result = fallbackFileSuggestions('@example', process.cwd(), new AbortController().signal);
  child.stdout.write(`example.ts\0${Array.from({ length: 10_000 }, (_, i) => `nested/example-${i}.ts\0`).join('')}example-after-limit.ts\0`);
  const suggestions = await result;
  expect(suggestions?.items).toHaveLength(20);
  expect(suggestions?.items[0]?.value).toBe('@example.ts');
  expect(suggestions?.items.some(item => item.value.includes('after-limit'))).toBe(false);
  expect(child.kill).toHaveBeenCalledOnce();
});

it('bounds git output bytes even without a record delimiter', async () => {
  const child = mockGit();
  const result = fallbackFileSuggestions('@', process.cwd(), new AbortController().signal);
  child.stdout.write('a'.repeat(2 * 1024 * 1024 + 1));
  expect(await result).toBeNull();
  expect(child.kill).toHaveBeenCalledOnce();
});

it('kills an in-flight git search on abort', async () => {
  const child = mockGit();
  const abort = new AbortController();
  const result = fallbackFileSuggestions('@', process.cwd(), abort.signal);
  abort.abort();
  expect(await result).toBeNull();
  expect(child.kill).toHaveBeenCalledOnce();
});

it('ends a stalled git search at the time limit', async () => {
  vi.useFakeTimers();
  const child = mockGit();
  const result = fallbackFileSuggestions('@', process.cwd(), new AbortController().signal);
  await vi.advanceTimersByTimeAsync(1_500);
  expect(await result).toBeNull();
  expect(child.kill).toHaveBeenCalledOnce();
});

it('bounds directory entries when git is unavailable', async () => {
  const child = mockGit();
  let visited = 0;
  const directory = {
    async *[Symbol.asyncIterator]() {
      for (let i = 0; i < 10_100; i++) {
        visited++;
        yield { name: `file-${i}`, isDirectory: () => false, isFile: () => true };
      }
    },
  };
  vi.spyOn(fs, 'opendir').mockResolvedValue(directory as unknown as Awaited<ReturnType<typeof fs.opendir>>);
  syncBuiltinESMExports();
  const result = fallbackFileSuggestions('@file', process.cwd(), new AbortController().signal);
  child.emit('error', new Error('git not installed'));
  expect((await result)?.items).toHaveLength(20);
  expect(visited).toBeLessThanOrEqual(10_001);
  expect(fs.opendir).toHaveBeenCalledOnce();
});

it('stops directory iteration on abort', async () => {
  const child = mockGit();
  const abort = new AbortController();
  let continued = false;
  let finishClosing: () => void = () => {};
  const closed = new Promise<void>(resolve => { finishClosing = resolve; });
  const directory = {
    async *[Symbol.asyncIterator]() {
      try {
        abort.abort();
        yield { name: 'file.ts', isDirectory: () => false, isFile: () => true };
        continued = true;
      } finally { finishClosing(); }
    },
  };
  vi.spyOn(fs, 'opendir').mockResolvedValue(directory as unknown as Awaited<ReturnType<typeof fs.opendir>>);
  syncBuiltinESMExports();
  const result = fallbackFileSuggestions('@', process.cwd(), abort.signal);
  child.emit('error', new Error('git not installed'));
  expect(await result).toBeNull();
  await closed;
  expect(continued).toBe(false);
});

it('ends a stalled directory read at the time limit', async () => {
  vi.useFakeTimers();
  const child = mockGit();
  vi.spyOn(fs, 'opendir').mockReturnValue(new Promise(() => {}));
  syncBuiltinESMExports();
  const result = fallbackFileSuggestions('@', process.cwd(), new AbortController().signal);
  child.emit('error', new Error('git not installed'));
  await vi.advanceTimersByTimeAsync(1_500);
  expect(await result).toBeNull();
});

it('does not start a search for a cancelled request or a non-mention', async () => {
  mockGit();
  const abort = new AbortController(); abort.abort();
  expect(await fallbackFileSuggestions('@', process.cwd(), abort.signal)).toBeNull();
  expect(await fallbackFileSuggestions('name@example', process.cwd(), new AbortController().signal)).toBeNull();
  expect(childProcess.spawn).not.toHaveBeenCalled();
});
