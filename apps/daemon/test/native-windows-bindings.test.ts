import type { BigIntStats } from 'node:fs';
import { join, parse, toNamespacedPath } from 'node:path';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const ffi = vi.hoisted(() => ({ size: 32, elevated: 1, elevationSize: 4, success: true, lastError: vi.fn(() => 0), close: vi.fn(), attributes: vi.fn(() => 0), security: vi.fn(), lstat: vi.fn(), load: vi.fn(),
  openDirectory: vi.fn(), createDirectory: vi.fn(), fileInformation: vi.fn(), free: vi.fn(), descriptor: {} }));
vi.mock('node:fs', () => ({ lstatSync: (...args: unknown[]) => ffi.lstat(...args) }));
vi.mock('../src/daemon/native-ownership.js', () => ({
  requireOwnershipPlatform: () => 'win32',
  DaemonSecurityError: class extends Error { constructor(readonly code: string, message: string) { super(message); } },
}));
vi.mock('koffi', () => ({ default: {
  load: (...args: unknown[]) => { ffi.load(...args); return { func: (declaration: string, name?: string) => {
    if (name === 'CreateFileW') return ffi.openDirectory;
    if (name === 'CreateDirectoryW') return ffi.createDirectory;
    if (declaration.includes('GetFileInformationByHandleEx')) return ffi.fileInformation;
    if (declaration.includes('GetLastError')) return ffi.lastError;
    if (declaration.includes('CloseHandle')) return ffi.close;
    if (declaration.includes('LocalFree')) return ffi.free;
    if (declaration.includes('ConvertStringSecurityDescriptorToSecurityDescriptorW')) return (_text: string, _version: number, descriptor: unknown[]) => { descriptor[0] = ffi.descriptor; return 1; };
    if (declaration.includes('GetFileAttributesW')) return ffi.attributes;
    if (declaration.includes('GetNamedSecurityInfoW')) return ffi.security;
    if (declaration.includes('GetAclInformation')) return (_acl: unknown, information: Buffer) => { information.writeUInt32LE(8, 4); return 1; };
    if (declaration.includes('OpenProcessToken')) return (_process: unknown, _access: number, token: unknown[]) => { token[0] = {}; return 1; };
    if (declaration.includes('GetTokenInformation')) return (_token: unknown, kind: number, buffer: Buffer | null, _size: number, needed: number[]) => {
      needed[0] = kind === 20 ? ffi.elevationSize : ffi.size;
      if (!buffer) return 0;
      if (kind === 20) buffer.writeUInt32LE(ffi.elevated);
      return Number(ffi.success);
    };
    if (declaration.includes('ConvertSidToStringSidW')) return (_sid: unknown, text: unknown[]) => { text[0] = {}; return 1; };
    return () => 0;
  } }; },
  struct: () => ({}), pointer: (value: unknown) => value, address: () => 1n,
  sizeof: (type: unknown) => type === 'void *' ? 8 : 24,
  decode: (value: unknown) => Buffer.isBuffer(value) ? {} : 'S-1-5-21-123',
} }));

beforeEach(() => {
  vi.resetModules(); vi.clearAllMocks();
  vi.stubGlobal('process', { ...process, platform: 'win32' });
  ffi.size = 32; ffi.elevated = 1; ffi.elevationSize = 4; ffi.success = true;
  ffi.lstat.mockReturnValue({ dev: 1n, ino: 2n });
  ffi.openDirectory.mockImplementation((path: string) => ({ path }));
  ffi.createDirectory.mockReturnValue(1);
  ffi.fileInformation.mockImplementation((_handle, _kind, info: Buffer) => { info.writeUInt32LE(0x10); return 1; });
  ffi.security.mockImplementation((_path: string, _kind: number, _information: number, owner: unknown[], _group: unknown, dacl: unknown[] | null, _sacl: unknown, descriptor: unknown[]) => {
    owner[0] = {}; if (dacl) dacl[0] = {}; descriptor[0] = {}; return 0;
  });
});

describe('Windows session directory creation', () => {
  const principal = 'S-1-5-21-123';
  const store = join(parse(process.cwd()).root, 'store');
  const directory = join(store, 'sessions');

  beforeEach(() => {
    ffi.lstat.mockImplementation((path: string) => {
      if (path === directory && !ffi.createDirectory.mock.calls.length) throw Object.assign(new Error('Missing directory'), { code: 'ENOENT' });
      return { dev: 1n, ino: 2n, isDirectory: () => true, isSymbolicLink: () => false };
    });
  });

  it('creates a protected child and holds directory handles until the transcript is written', async () => {
    const native = await import('../src/daemon/native-windows.js');
    const write = vi.fn(() => expect(ffi.close).not.toHaveBeenCalled());
    native.withNewWindowsSessionDirectory(directory, principal, vi.fn(), write);
    expect(ffi.openDirectory.mock.calls.map(([path, , share]) => [path, share])).toEqual([[toNamespacedPath(store), 3], [toNamespacedPath(directory), 3]]);
    expect(ffi.createDirectory).toHaveBeenCalledWith(toNamespacedPath(directory), { length: 24, descriptor: ffi.descriptor, inheritHandle: 0 });
    expect(write).toHaveBeenCalledOnce();
    expect(ffi.close.mock.calls.map(([handle]) => handle.path)).toEqual([toNamespacedPath(directory), toNamespacedPath(store)]);
  });

  it.each(['reparse directory', 'creation collision'])('fails closed on a %s', async reason => {
    if (reason === 'reparse directory') ffi.fileInformation.mockImplementation((_handle, _kind, info: Buffer) => { info.writeUInt32LE(0x410); return 1; });
    else { ffi.createDirectory.mockReturnValue(0); ffi.lastError.mockReturnValueOnce(183); }
    const native = await import('../src/daemon/native-windows.js');
    const write = vi.fn();
    expect(() => native.withNewWindowsSessionDirectory(directory, principal, vi.fn(), write)).toThrow(expect.objectContaining({ code: 'unsafe_path' }));
    expect(write).not.toHaveBeenCalled();
    expect(ffi.close).toHaveBeenCalledOnce();
  });
});
afterEach(() => vi.unstubAllGlobals());

describe('Windows token binding contracts', () => {
  it.each(['darwin', 'linux', 'freebsd'])('returns false on %s without loading Windows bindings', async platform => {
    vi.stubGlobal('process', { ...process, platform });
    const native = await import('../src/daemon/native-windows.js');
    expect(native.windowsProcessElevated()).toBe(false); expect(ffi.load).not.toHaveBeenCalled(); expect(ffi.close).not.toHaveBeenCalled();
  });

  it('uses the returned token size without a second-call GetLastError check', async () => {
    const native = await import('../src/daemon/native-windows.js');
    expect(native.windowsAccountPrincipal()).toBe('S-1-5-21-123');
    expect(ffi.lastError).not.toHaveBeenCalled(); expect(ffi.close).toHaveBeenCalledOnce();
  });

  it.each([0, 7, 65_537])('fails closed for an invalid token size of %s', async size => {
    ffi.size = size; const native = await import('../src/daemon/native-windows.js');
    expect(() => native.windowsAccountPrincipal()).toThrow(expect.objectContaining({ code: 'native_failure' }));
    expect(ffi.close).toHaveBeenCalledOnce();
  });

  it.each([0, 1])('reads TokenElevation as a DWORD with value %s', async elevated => {
    ffi.elevated = elevated; const native = await import('../src/daemon/native-windows.js');
    expect(native.windowsProcessElevated()).toBe(Boolean(elevated)); expect(ffi.close).toHaveBeenCalledOnce();
  });

  it.each(['failure', 'size'])('fails closed on an elevation query %s', async failure => {
    if (failure === 'failure') ffi.success = false; else ffi.elevationSize = 0;
    const native = await import('../src/daemon/native-windows.js');
    expect(() => native.windowsProcessElevated()).toThrow(expect.objectContaining({ code: 'native_failure' }));
    expect(ffi.close).toHaveBeenCalledOnce();
  });
});

describe.each(['owned', 'file', 'directory'] as const)('Windows %s path identity checks', kind => {
  let check: () => void;
  beforeEach(async () => {
    const native = await import('../src/daemon/native-windows.js');
    const stat = { dev: 1n, ino: 2n, nlink: 1n, isFile: () => kind !== 'directory', isDirectory: () => kind === 'directory', isSymbolicLink: () => false } as BigIntStats;
    check = () => kind === 'owned' ? native.assertWindowsOwnedFile('state', stat, 'S-1-5-21-123') : native.assertWindowsPrivatePath('state', stat, 'S-1-5-21-123', kind);
  });

  it('checks path identity after native security checks', () => {
    expect(check).not.toThrow(); expect(ffi.lstat).toHaveBeenCalledWith('state', { bigint: true });
    expect(ffi.attributes.mock.invocationCallOrder[0]).toBeLessThan(ffi.lstat.mock.invocationCallOrder[0]!);
    expect(ffi.security.mock.invocationCallOrder[0]).toBeLessThan(ffi.lstat.mock.invocationCallOrder[0]!);
  });

  it.each(['dev', 'ino'] as const)('rejects a replacement path with a different %s', field => {
    ffi.lstat.mockReturnValue({ dev: 1n, ino: 2n, [field]: 3n });
    expect(check).toThrow(expect.objectContaining({ code: 'unsafe_path' }));
  });

  it('fails closed if the checked path disappears', () => {
    const error = Object.assign(new Error('Path removed'), { code: 'ENOENT' });
    ffi.lstat.mockImplementation(() => { throw error; });
    expect(check).toThrow(error);
  });
});
