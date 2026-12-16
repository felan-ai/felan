import {
  createSilentLogger,
  type AgentRuntime,
  type AgentRuntimeStorage,
  type ExecOptions,
  type ExecResult,
} from '@felan-ai/agent-core';
import { afterEach, describe, expect, it, vi } from 'vitest';

const cryptoMock = vi.hoisted(() => ({
  sha512: undefined as string | undefined,
  platformSha512: undefined as string | undefined,
  sha256: undefined as string | undefined,
}));

vi.mock('node:crypto', async (importOriginal) => {
  const original = await importOriginal<typeof import('node:crypto')>();
  return {
    ...original,
    createHash: (algorithm: string) => ({
      update: (content: Uint8Array) => {
        const mocked = algorithm === 'sha512'
          ? content[0] === 2 ? cryptoMock.platformSha512 : cryptoMock.sha512
          : cryptoMock.sha256;
        return mocked ? { digest: () => mocked } : original.createHash(algorithm).update(content);
      },
    }),
  };
});

import {
  inspectAgentBrowserRuntime,
  invalidateAgentBrowserRuntimeCache,
  installManagedAgentBrowser,
  managedAgentBrowserDirectory,
  managedAgentBrowserExecutable,
  MANAGED_AGENT_BROWSER_VERSION,
  resolveReviewedAgentBrowserAsset,
} from '../src/installer.js';

const REVIEWED_ARCHIVE_SHA512 = 'Uqhols+f/lDzeUCIfbqlAFuDg2i0BoPRLruFN+hoXJVsGENUVfB77Cgs0MI5WgtqIw3Jp+dWFqsgsI+MyaM/6Q==';
const REVIEWED_PLATFORM_ARCHIVE_SHA512 = 'aXZ6WQx0vTf+vnxytm1B7ycprkcJ82NA8PzCXj9XisvhTeD0OqlJGMeKxgXXtEdZWY1/CI0oEUbMotcX4p2mfg==';
const REVIEWED_DARWIN_ARM64_SHA256 = '2d066f18d715ef7e89eb5bd4026cd2a266e9532c9e1dcd07fe018bdf87183fc7';
const SEEDED_INSTALLATION_ID = '00000000-0000-4000-8000-000000000000';

afterEach(() => {
  cryptoMock.sha512 = undefined;
  cryptoMock.platformSha512 = undefined;
  cryptoMock.sha256 = undefined;
});

describe('agent-browser runtime installation', () => {
  it('maps only reviewed native release assets', () => {
    expect(MANAGED_AGENT_BROWSER_VERSION).toBe('0.45.1');
    expect(resolveReviewedAgentBrowserAsset('darwin', 'arm64')).toEqual({
      name: 'agent-browser-darwin-arm64',
      sha256: REVIEWED_DARWIN_ARM64_SHA256,
      archiveUrl: 'https://registry.npmjs.org/@agent-browser/cli-darwin-arm64/-/cli-darwin-arm64-0.45.1.tgz',
      archiveSha512: REVIEWED_PLATFORM_ARCHIVE_SHA512,
      executableName: 'agent-browser',
    });
    expect(resolveReviewedAgentBrowserAsset('darwin', 'aarch64')).toEqual(
      resolveReviewedAgentBrowserAsset('darwin', 'arm64'),
    );
    expect(resolveReviewedAgentBrowserAsset('freebsd', 'x64')).toBeUndefined();
    expect(resolveReviewedAgentBrowserAsset('linux', 'ppc64')).toBeUndefined();
  });

  it.each([
    ['darwin', 'x86_64', false, 'agent-browser-darwin-x64', 'cli-darwin-x64', 'agent-browser'],
    ['linux', 'arm64', false, 'agent-browser-linux-arm64', 'cli-linux-arm64-gnu', 'agent-browser'],
    ['linux', 'x64', false, 'agent-browser-linux-x64', 'cli-linux-x64-gnu', 'agent-browser'],
    ['linux', 'arm64', true, 'agent-browser-linux-musl-arm64', 'cli-linux-arm64-musl', 'agent-browser'],
    ['linux', 'x64', true, 'agent-browser-linux-musl-x64', 'cli-linux-x64-musl', 'agent-browser'],
    ['win32', 'x64', false, 'agent-browser-win32-x64.exe', 'cli-win32-x64-msvc', 'agent-browser.exe'],
    ['win32', 'arm64', false, 'agent-browser-win32-x64.exe', 'cli-win32-x64-msvc', 'agent-browser.exe'],
  ] as const)('maps %s %s with musl=%s to %s', (platform, arch, musl, name, packageName, executableName) => {
    expect(resolveReviewedAgentBrowserAsset(platform, arch, musl)).toMatchObject({
      name,
      archiveUrl: `https://registry.npmjs.org/@agent-browser/${packageName}/-/${packageName}-0.45.1.tgz`,
      archiveSha512: expect.stringMatching(/^[A-Za-z0-9+/]{86}==$/u),
      executableName,
    });
  });

  it('uses an agent-storage package path and prefers managed detection over PATH', async () => {
    cryptoMock.sha256 = REVIEWED_DARWIN_ARM64_SHA256;
    const runtime = new MemoryRuntime(async (command) => (
      command.endsWith('/bin/agent-browser')
        ? result(`agent-browser ${MANAGED_AGENT_BROWSER_VERSION}\n`)
        : result('', 127, 'not found')
    ));
    seedManagedInstallation(runtime);
    const environment = { platform: 'darwin' as const, arch: 'arm64' };

    expect(managedAgentBrowserDirectory(runtime)).toBe(
      `/agent/browser/agent-browser-${MANAGED_AGENT_BROWSER_VERSION}`,
    );
    await expect(managedAgentBrowserExecutable(runtime, environment)).resolves.toBe(
      `/agent/browser/agent-browser-${MANAGED_AGENT_BROWSER_VERSION}/installs/${SEEDED_INSTALLATION_ID}/bin/agent-browser`,
    );
    await expect(inspectAgentBrowserRuntime(runtime, environment)).resolves.toMatchObject({
      available: true,
      invocation: { source: 'managed', version: MANAGED_AGENT_BROWSER_VERSION },
    });
    expect(runtime.execCalls.some((call) => call.command === 'agent-browser')).toBe(false);
  });

  it('does not execute an unmarked or digest-mismatched managed binary', async () => {
    cryptoMock.sha256 = 'changed';
    const runtime = new MemoryRuntime(async (command) => (
      command === 'agent-browser'
        ? result(`agent-browser ${MANAGED_AGENT_BROWSER_VERSION}`)
        : result('', 1, 'managed binary must not execute')
    ));
    seedManagedInstallation(runtime);

    await expect(inspectAgentBrowserRuntime(runtime, {
      platform: 'darwin',
      arch: 'arm64',
    })).resolves.toMatchObject({
      available: true,
      invocation: { source: 'path' },
    });
    expect(runtime.execCalls.some((call) => call.command.includes('/agent/'))).toBe(false);

    runtime.agent.files.delete(
      `browser/agent-browser-${MANAGED_AGENT_BROWSER_VERSION}/installs/${SEEDED_INSTALLATION_ID}/.felan-install.json`,
    );
    await inspectAgentBrowserRuntime(runtime, { platform: 'darwin', arch: 'arm64' });
    expect(runtime.execCalls.some((call) => call.command.includes('/agent/'))).toBe(false);
  });

  it.each([undefined, 'changed'])('rejects a marker with platform archive SHA-512 %s', async (digest) => {
    cryptoMock.sha256 = REVIEWED_DARWIN_ARM64_SHA256;
    const runtime = new MemoryRuntime(async () => result('', 127, 'not found'));
    seedManagedInstallation(runtime);
    const markerPath = `browser/agent-browser-${MANAGED_AGENT_BROWSER_VERSION}/installs/${SEEDED_INSTALLATION_ID}/.felan-install.json`;
    const marker = JSON.parse(new TextDecoder().decode(runtime.agent.files.get(markerPath))) as Record<string, unknown>;
    marker.platformArchiveSha512 = digest;
    runtime.agent.files.set(markerPath, new TextEncoder().encode(JSON.stringify(marker)));

    await expect(managedAgentBrowserExecutable(runtime, {
      platform: 'darwin', arch: 'arm64',
    })).resolves.toBeUndefined();
    await expect(inspectAgentBrowserRuntime(runtime, {
      platform: 'darwin', arch: 'arm64',
    })).resolves.toMatchObject({
      available: false,
      reason: expect.stringContaining('marker is missing or invalid'),
    });
    expect(runtime.execCalls.map((call) => call.command)).toEqual(['agent-browser']);
  });

  it('does not discover a binary at the old platform-named location', async () => {
    cryptoMock.sha256 = REVIEWED_DARWIN_ARM64_SHA256;
    const runtime = new MemoryRuntime(async () => result('', 127, 'not found'));
    seedManagedInstallation(runtime);
    const root = `browser/agent-browser-${MANAGED_AGENT_BROWSER_VERSION}/installs/${SEEDED_INSTALLATION_ID}`;
    runtime.agent.files.delete(`${root}/bin/agent-browser`);
    runtime.agent.files.set(`${root}/bin/agent-browser-darwin-arm64`, Uint8Array.from([4, 5, 6]));

    await expect(managedAgentBrowserExecutable(runtime, {
      platform: 'darwin', arch: 'arm64',
    })).resolves.toBeUndefined();
    expect(runtime.execCalls).toHaveLength(0);
  });

  it('accepts a version-reporting PATH CLI and returns bounded missing diagnostics', async () => {
    const pathRuntime = new MemoryRuntime(async (command) => (
      command === 'agent-browser'
        ? result(`agent-browser ${MANAGED_AGENT_BROWSER_VERSION}`)
        : result('', 127, 'missing')
    ));
    await expect(inspectAgentBrowserRuntime(pathRuntime, {
      platform: 'darwin',
      arch: 'arm64',
    })).resolves.toMatchObject({
      available: true,
      invocation: { command: 'agent-browser', source: 'path', version: MANAGED_AGENT_BROWSER_VERSION },
    });

    const mismatched = new MemoryRuntime(async (command) => (
      command === 'agent-browser'
        ? result('agent-browser 0.34.0')
        : result('', 127, 'missing')
    ));
    await expect(inspectAgentBrowserRuntime(mismatched, {
      platform: 'darwin',
      arch: 'arm64',
    })).resolves.toMatchObject({
      available: false,
      reason: expect.stringContaining('does not match reviewed'),
    });

    const missing = new MemoryRuntime(async () => result('', 127, `missing\u0000${'x'.repeat(2_000)}`));
    const detected = await inspectAgentBrowserRuntime(missing, {
      platform: 'darwin',
      arch: 'arm64',
    });
    expect(detected).toMatchObject({ available: false });
    if (!detected.available) {
      expect(detected.reason).toContain('/dependencies');
      expect(detected.reason.length).toBeLessThanOrEqual(700);
      expect(detected.reason).not.toContain('\u0000');
    }
  });

  it('briefly caches unavailable default discovery and supports explicit invalidation', async () => {
    const runtime = new MemoryRuntime(async () => result('', 127, 'missing'));

    await inspectAgentBrowserRuntime(runtime);
    await inspectAgentBrowserRuntime(runtime);
    expect(runtime.execCalls.filter((call) => call.command === 'agent-browser')).toHaveLength(1);

    invalidateAgentBrowserRuntimeCache(runtime);
    await inspectAgentBrowserRuntime(runtime);
    expect(runtime.execCalls.filter((call) => call.command === 'agent-browser')).toHaveLength(2);
  });

  it('downloads and verifies both pinned archives, bundled skill, binary, and exact version', async () => {
    cryptoMock.sha512 = REVIEWED_ARCHIVE_SHA512;
    cryptoMock.platformSha512 = REVIEWED_PLATFORM_ARCHIVE_SHA512;
    cryptoMock.sha256 = REVIEWED_DARWIN_ARM64_SHA256;
    let runtime!: MemoryRuntime;
    let extractedRelativePath: string | undefined;
    const markerPresenceAtVersionProbes: boolean[] = [];
    runtime = new MemoryRuntime(async (command, args) => {
      if (command === 'curl') {
        writeDownloadedArchive(runtime, args);
        return result();
      }
      if (command === 'tar') {
        extractedRelativePath = writeExtractedPackage(runtime, args);
        return result();
      }
      if (command === 'chmod') return result();
      if (command.endsWith('/bin/agent-browser')) {
        markerPresenceAtVersionProbes.push(
          [...runtime.agent.files.keys()].some((path) => path.endsWith('/.felan-install.json')),
        );
        return result(`agent-browser ${MANAGED_AGENT_BROWSER_VERSION}`);
      }
      return result('', 127, 'unexpected command');
    });
    const statuses: string[] = [];

    const installed = await installManagedAgentBrowser(
      runtime,
      (status) => statuses.push(status),
      { platform: 'darwin', arch: 'arm64' },
    );

    expect(installed).toMatchObject({
      available: true,
      invocation: {
        command: expect.stringMatching(new RegExp(
          `^/agent/browser/agent-browser-${MANAGED_AGENT_BROWSER_VERSION.replaceAll('.', '\\.')}/installs/[0-9a-f-]{36}/bin/agent-browser$`,
          'u',
        )),
        source: 'managed',
        version: MANAGED_AGENT_BROWSER_VERSION,
      },
    });
    const downloads = runtime.execCalls.filter((call) => call.command === 'curl');
    expect(downloads).toHaveLength(2);
    for (const [index, url] of [
      `https://registry.npmjs.org/agent-browser/-/agent-browser-${MANAGED_AGENT_BROWSER_VERSION}.tgz`,
      'https://registry.npmjs.org/@agent-browser/cli-darwin-arm64/-/cli-darwin-arm64-0.45.1.tgz',
    ].entries()) {
      expect(downloads[index]?.args).toEqual([
        '--proto', '=https', '--tlsv1.2', '--fail', '--silent', '--show-error', '--location',
        '--max-filesize', String(96 * 1024 * 1024), url, '--output', expect.any(String),
      ]);
    }
    expect(extractedRelativePath).toBeDefined();
    const extractedPath = `/agent/${extractedRelativePath!}`;
    const extractions = runtime.execCalls.filter((call) => call.command === 'tar');
    expect(extractions.map((call) => call.args)).toEqual([[
      '-xzf',
      expect.stringMatching(/\/session\/browser\/install-.+\.tgz$/u),
      '-C',
      extractedPath,
      '--strip-components=1',
    ], [
      '-xzf',
      expect.stringMatching(/\/session\/browser\/install-.+-platform\.tgz$/u),
      '-C',
      `${extractedPath}/bin`,
      '--strip-components=2',
      'package/bin/agent-browser',
    ]]);
    expect(runtime.execCalls.find((call) => call.command === 'chmod')?.args).toEqual([
      '755',
      `${extractedPath}/bin/agent-browser`,
    ]);
    expect(runtime.execCalls.map((call) => call.command)).toEqual([
      'curl', 'curl', 'tar', 'tar', 'chmod', `${extractedPath}/bin/agent-browser`,
    ]);
    expect(statuses).toHaveLength(4);
    expect(markerPresenceAtVersionProbes).toEqual([false]);
    expect(runtime.session.files.size).toBe(0);
    expect(JSON.parse(new TextDecoder().decode(runtime.agent.files.get(
      `${extractedRelativePath!}/.felan-install.json`,
    )))).toEqual({
      schemaVersion: 1,
      package: 'agent-browser',
      version: MANAGED_AGENT_BROWSER_VERSION,
      archiveSha512: REVIEWED_ARCHIVE_SHA512,
      platformArchiveSha512: REVIEWED_PLATFORM_ARCHIVE_SHA512,
      asset: 'agent-browser-darwin-arm64',
      assetSha256: REVIEWED_DARWIN_ARM64_SHA256,
    });
    runtime.execCalls.length = 0;
    await expect(inspectAgentBrowserRuntime(runtime, {
      platform: 'darwin',
      arch: 'arm64',
    })).resolves.toMatchObject({ available: true, invocation: { source: 'managed' } });
    expect(markerPresenceAtVersionProbes).toEqual([false, true]);
  });

  it('refuses a platform archive digest mismatch before extracting either archive', async () => {
    cryptoMock.sha512 = REVIEWED_ARCHIVE_SHA512;
    cryptoMock.platformSha512 = 'changed';
    let runtime!: MemoryRuntime;
    runtime = new MemoryRuntime(async (command, args) => {
      if (command === 'curl') writeDownloadedArchive(runtime, args);
      return result();
    });

    await expect(installManagedAgentBrowser(runtime, () => {}, {
      platform: 'darwin', arch: 'arm64',
    })).resolves.toMatchObject({
      available: false,
      reason: expect.stringContaining('agent-browser-darwin-arm64 archive did not match the reviewed SHA-512'),
    });
    expect(runtime.execCalls.map((call) => call.command)).toEqual(['curl', 'curl']);
    expect(runtime.session.files.size).toBe(0);
    expect(runtime.agent.files.size).toBe(0);
  });

  it.each([
    ['binary digest mismatch', 'changed', MANAGED_AGENT_BROWSER_VERSION, 'SHA-256'],
    ['wrong CLI version', REVIEWED_DARWIN_ARM64_SHA256, '0.37.1', 'instead of 0.45.1'],
  ] as const)('cleans up a %s without changing existing installs', async (_label, binaryDigest, version, diagnostic) => {
    cryptoMock.sha512 = REVIEWED_ARCHIVE_SHA512;
    cryptoMock.platformSha512 = REVIEWED_PLATFORM_ARCHIVE_SHA512;
    cryptoMock.sha256 = binaryDigest;
    let runtime!: MemoryRuntime;
    runtime = new MemoryRuntime(async (command, args) => {
      if (command === 'curl') writeDownloadedArchive(runtime, args);
      if (command === 'tar') writeExtractedPackage(runtime, args);
      return command.endsWith('/bin/agent-browser') ? result(`agent-browser ${version}`) : result();
    });
    const existingPath = 'browser/agent-browser-0.37.1/installs/previous/bin/agent-browser-darwin-arm64';
    const existingBinary = Uint8Array.from([7, 8, 9]);
    runtime.agent.files.set(existingPath, existingBinary);

    await expect(installManagedAgentBrowser(runtime, () => {}, {
      platform: 'darwin', arch: 'arm64',
    })).resolves.toMatchObject({
      available: false,
      reason: expect.stringContaining(diagnostic),
    });
    expect(runtime.execCalls.filter((call) => call.command === 'tar')).toHaveLength(2);
    if (binaryDigest === 'changed') {
      expect(runtime.execCalls.map((call) => call.command)).toEqual(['curl', 'curl', 'tar', 'tar']);
    }
    expect(runtime.session.files.size).toBe(0);
    expect([...runtime.agent.files.entries()]).toEqual([[existingPath, existingBinary]]);
  });

  it('extracts the Windows executable without overwriting package metadata or running chmod', async () => {
    const asset = resolveReviewedAgentBrowserAsset('win32', 'x64')!;
    cryptoMock.sha512 = REVIEWED_ARCHIVE_SHA512;
    cryptoMock.platformSha512 = asset.archiveSha512;
    cryptoMock.sha256 = asset.sha256;
    let runtime!: MemoryRuntime;
    runtime = new MemoryRuntime(async (command, args) => {
      if (command === 'curl') writeDownloadedArchive(runtime, args);
      if (command === 'tar') writeExtractedPackage(runtime, args);
      return command.endsWith('/bin/agent-browser.exe')
        ? result(`agent-browser ${MANAGED_AGENT_BROWSER_VERSION}`)
        : result();
    });

    const installed = await installManagedAgentBrowser(runtime, () => {}, {
      platform: 'win32', arch: 'x64',
    });
    expect(installed).toMatchObject({
      available: true,
      invocation: { command: expect.stringMatching(/\/bin\/agent-browser\.exe$/u) },
    });
    expect(runtime.execCalls.filter((call) => call.command === 'tar').at(-1)?.args.slice(-2))
      .toEqual(['--strip-components=2', 'package/bin/agent-browser.exe']);
    expect(runtime.execCalls.some((call) => call.command === 'chmod')).toBe(false);
    expect(runtime.session.files.size).toBe(0);
    await expect(inspectAgentBrowserRuntime(runtime, {
      platform: 'win32', arch: 'x64',
    })).resolves.toMatchObject({ available: true, invocation: { source: 'managed' } });
  });

  it('refuses changed archives and unsupported hosts without extracting anything', async () => {
    cryptoMock.sha512 = 'changed';
    const runtime = new MemoryRuntime(async (command, args) => {
      if (command === 'curl') {
        runtime.writeAbsolute(args.at(-1)!, Uint8Array.from([1]));
        return result();
      }
      return result();
    });
    const changed = await installManagedAgentBrowser(runtime, () => {}, {
      platform: 'darwin',
      arch: 'arm64',
    });
    expect(changed).toMatchObject({ available: false, reason: expect.stringContaining('SHA-512') });
    expect(runtime.execCalls.some((call) => call.command === 'tar')).toBe(false);
    expect(runtime.agent.files.size).toBe(0);
    expect(runtime.session.files.size).toBe(0);

    cryptoMock.sha512 = REVIEWED_ARCHIVE_SHA512;
    cryptoMock.platformSha512 = REVIEWED_PLATFORM_ARCHIVE_SHA512;
    let extractionRuntime!: MemoryRuntime;
    extractionRuntime = new MemoryRuntime(async (command, args) => {
      if (command === 'curl') {
        writeDownloadedArchive(extractionRuntime, args);
        return result();
      }
      if (command === 'tar') {
        const packagePath = args[args.indexOf('-C') + 1]!;
        const packageRelativePath = packagePath.slice('/agent/'.length);
        extractionRuntime.agent.files.set(
          `${packageRelativePath}/partial`,
          Uint8Array.from([1]),
        );
        return result('', 1, 'extract failed');
      }
      return result();
    });
    await expect(installManagedAgentBrowser(extractionRuntime, () => {}, {
      platform: 'darwin',
      arch: 'arm64',
    })).resolves.toMatchObject({ available: false, reason: expect.stringContaining('extract') });
    expect(extractionRuntime.agent.files.size).toBe(0);
    expect(extractionRuntime.session.files.size).toBe(0);

    const unsupported = await installManagedAgentBrowser(runtime, () => {}, {
      platform: 'freebsd',
      arch: 'x64',
    });
    expect(unsupported).toMatchObject({
      available: false,
      reason: expect.stringContaining('freebsd-x64'),
    });
  });

  it('does not select the controller platform for non-host runtimes', async () => {
    const runtime = new MemoryRuntime(
      async (command) => command === 'agent-browser'
        ? result(`agent-browser ${MANAGED_AGENT_BROWSER_VERSION}`)
        : result('', 127, 'not found'),
      'docker',
    );

    await expect(inspectAgentBrowserRuntime(runtime)).resolves.toMatchObject({
      available: true,
      invocation: { command: 'agent-browser', source: 'path' },
    });
    expect(runtime.execCalls.map((call) => call.command)).toEqual(['agent-browser']);
    await expect(installManagedAgentBrowser(runtime)).resolves.toMatchObject({
      available: false,
      reason: expect.stringContaining('host runtimes'),
    });
  });

  it('isolates concurrent managed installations in separately verified directories', async () => {
    cryptoMock.sha512 = REVIEWED_ARCHIVE_SHA512;
    cryptoMock.platformSha512 = REVIEWED_PLATFORM_ARCHIVE_SHA512;
    cryptoMock.sha256 = REVIEWED_DARWIN_ARM64_SHA256;
    let runtime!: MemoryRuntime;
    runtime = new MemoryRuntime(async (command, args) => {
      if (command === 'curl') {
        writeDownloadedArchive(runtime, args);
        return result();
      }
      if (command === 'tar') {
        writeExtractedPackage(runtime, args);
        return result();
      }
      if (command === 'chmod') return result();
      if (command.endsWith('/bin/agent-browser')) {
        return result(`agent-browser ${MANAGED_AGENT_BROWSER_VERSION}`);
      }
      return result('', 127, 'unexpected command');
    });

    const installations = await Promise.all([
      installManagedAgentBrowser(runtime, () => {}, { platform: 'darwin', arch: 'arm64' }),
      installManagedAgentBrowser(runtime, () => {}, { platform: 'darwin', arch: 'arm64' }),
    ]);

    expect(installations).toEqual([
      expect.objectContaining({ available: true }),
      expect.objectContaining({ available: true }),
    ]);
    if (!installations[0]?.available || !installations[1]?.available) throw new Error('install failed');
    expect(installations[0].invocation.command).not.toBe(installations[1].invocation.command);
    expect([...runtime.agent.files.keys()].filter((path) => path.endsWith('/.felan-install.json')))
      .toHaveLength(2);
  });
});

class MemoryStorage implements AgentRuntimeStorage {
  readonly files = new Map<string, Uint8Array>();

  constructor(readonly root: string) {}

  async readFile(path: string): Promise<Uint8Array> {
    const content = this.files.get(normalize(path));
    if (!content) throw Object.assign(new Error(`Missing ${path}`), { code: 'ENOENT' });
    return content.slice();
  }

  async writeFile(path: string, content: Uint8Array): Promise<void> {
    this.files.set(normalize(path), content.slice());
  }

  async appendFile(path: string, content: Uint8Array): Promise<void> {
    const key = normalize(path);
    const existing = this.files.get(key);
    if (!existing) {
      this.files.set(key, content.slice());
      return;
    }
    const combined = new Uint8Array(existing.byteLength + content.byteLength);
    combined.set(existing, 0);
    combined.set(content, existing.byteLength);
    this.files.set(key, combined);
  }

  async listFiles(path: string): Promise<string[]> {
    const prefix = `${normalize(path)}/`;
    return [...this.files.keys()]
      .filter((entry) => entry.startsWith(prefix))
      .map((entry) => entry.slice(prefix.length));
  }

  async mkdir(): Promise<void> {}

  async remove(path: string, options?: { recursive?: boolean }): Promise<void> {
    const normalized = normalize(path);
    if (options?.recursive) {
      for (const key of [...this.files.keys()]) {
        if (key === normalized || key.startsWith(`${normalized}/`)) this.files.delete(key);
      }
      return;
    }
    this.files.delete(normalized);
  }
}

class MemoryRuntime implements AgentRuntime {
  readonly cwd = '/workspace';
  readonly logger = createSilentLogger();
  readonly session = new MemoryStorage('/session');
  readonly agent = new MemoryStorage('/agent');
  readonly execCalls: Array<{ command: string; args: readonly string[]; options?: ExecOptions }> = [];

  constructor(
    readonly handler: (
      command: string,
      args: readonly string[],
      options?: ExecOptions,
    ) => Promise<ExecResult>,
    readonly kind: AgentRuntime['kind'] = 'host',
  ) {}

  storage(scope: 'session' | 'agent' = 'session'): AgentRuntimeStorage {
    return scope === 'agent' ? this.agent : this.session;
  }

  writeAbsolute(path: string, content: Uint8Array): void {
    if (path.startsWith(`${this.session.root}/`)) {
      this.session.files.set(path.slice(this.session.root.length + 1), content.slice());
      return;
    }
    if (path.startsWith(`${this.agent.root}/`)) {
      this.agent.files.set(path.slice(this.agent.root.length + 1), content.slice());
      return;
    }
    throw new Error(`Unexpected absolute path: ${path}`);
  }

  async exec(command: string, args: readonly string[], options?: ExecOptions): Promise<ExecResult> {
    this.execCalls.push({ command, args: [...args], ...(options ? { options } : {}) });
    return this.handler(command, args, options);
  }

  async shell(): Promise<ExecResult> { throw new Error('unused'); }
  async readFile(): Promise<Uint8Array> { throw new Error('unused'); }
  async writeFile(
    path: string,
    content: Uint8Array,
    options?: { readonly exclusive?: boolean },
  ): Promise<void> {
    if (!path.startsWith(`${this.agent.root}/`)) throw new Error(`Unexpected write path: ${path}`);
    const relativePath = path.slice(this.agent.root.length + 1);
    if (options?.exclusive && this.agent.files.has(relativePath)) {
      throw Object.assign(new Error(`Exists: ${path}`), { code: 'EEXIST' });
    }
    this.agent.files.set(relativePath, content.slice());
  }
  async listFiles(): Promise<string[]> { throw new Error('unused'); }
  async mkdir(): Promise<void> { throw new Error('unused'); }
  async remove(): Promise<void> { throw new Error('unused'); }
}

function result(stdout = '', code = 0, stderr = ''): ExecResult {
  return { stdout, stderr, code, killed: false };
}

function normalize(path: string): string {
  return path.replace(/^[/\\]+/u, '').replace(/\\/gu, '/');
}

function seedManagedInstallation(runtime: MemoryRuntime): void {
  const root = `browser/agent-browser-${MANAGED_AGENT_BROWSER_VERSION}/installs/${SEEDED_INSTALLATION_ID}`;
  runtime.agent.files.set(
    `${root}/package.json`,
    new TextEncoder().encode(JSON.stringify({ name: 'agent-browser', version: MANAGED_AGENT_BROWSER_VERSION })),
  );
  runtime.agent.files.set(`${root}/skill-data/core/SKILL.md`, new TextEncoder().encode('# core'));
  runtime.agent.files.set(`${root}/bin/agent-browser`, Uint8Array.from([4, 5, 6]));
  runtime.agent.files.set(
    `${root}/.felan-install.json`,
    new TextEncoder().encode(JSON.stringify({
      schemaVersion: 1,
      package: 'agent-browser',
      version: MANAGED_AGENT_BROWSER_VERSION,
      archiveSha512: REVIEWED_ARCHIVE_SHA512,
      platformArchiveSha512: REVIEWED_PLATFORM_ARCHIVE_SHA512,
      asset: 'agent-browser-darwin-arm64',
      assetSha256: REVIEWED_DARWIN_ARM64_SHA256,
    })),
  );
}

function writeExtractedPackage(runtime: MemoryRuntime, args: readonly string[]): string {
  const packagePath = args[args.indexOf('-C') + 1]!;
  if (args.includes('--strip-components=2')) {
    const file = args.at(-1)!.slice('package/bin/'.length);
    runtime.writeAbsolute(`${packagePath}/${file}`, Uint8Array.from([4, 5, 6]));
    return packagePath.slice(`${runtime.agent.root}/`.length).replace(/\/bin$/u, '');
  }
  const packageRelativePath = packagePath.slice(`${runtime.agent.root}/`.length);
  runtime.agent.files.set(
    `${packageRelativePath}/package.json`,
    new TextEncoder().encode(JSON.stringify({
      name: 'agent-browser',
      version: MANAGED_AGENT_BROWSER_VERSION,
    })),
  );
  runtime.agent.files.set(
    `${packageRelativePath}/skill-data/core/SKILL.md`,
    new TextEncoder().encode('# core'),
  );
  return packageRelativePath;
}

function writeDownloadedArchive(runtime: MemoryRuntime, args: readonly string[]): void {
  runtime.writeAbsolute(args.at(-1)!, Uint8Array.from([
    args.some((arg) => arg.includes('/@agent-browser/')) ? 2 : 1,
  ]));
}
