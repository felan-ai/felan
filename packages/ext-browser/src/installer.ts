import { createHash, randomUUID } from 'node:crypto';
import type { AgentRuntime, ExecResult } from '@felan-ai/agent-core';
import { joinRuntimePath } from './runtime-path.js';

export const MANAGED_AGENT_BROWSER_VERSION = '0.45.1';

const ARCHIVE_URL = `https://registry.npmjs.org/agent-browser/-/agent-browser-${MANAGED_AGENT_BROWSER_VERSION}.tgz`;
const ARCHIVE_SHA512_BASE64 = 'Uqhols+f/lDzeUCIfbqlAFuDg2i0BoPRLruFN+hoXJVsGENUVfB77Cgs0MI5WgtqIw3Jp+dWFqsgsI+MyaM/6Q==';
const MAX_ARCHIVE_BYTES = 96 * 1024 * 1024;
const DOWNLOAD_TIMEOUT_MS = 120_000;
const EXTRACT_TIMEOUT_MS = 120_000;
const PROBE_TIMEOUT_MS = 10_000;
const INSTALL_MARKER = '.felan-install.json';
const NEGATIVE_DETECTION_CACHE_MS = 5_000;

const unavailableDetectionCache = new WeakMap<AgentRuntime, {
  readonly expiresAt: number;
  readonly detection: AgentBrowserDetection;
}>();

const REVIEWED_ASSETS = {
  'agent-browser-darwin-arm64': {
    archiveUrl: 'https://registry.npmjs.org/@agent-browser/cli-darwin-arm64/-/cli-darwin-arm64-0.45.1.tgz',
    archiveSha512: 'aXZ6WQx0vTf+vnxytm1B7ycprkcJ82NA8PzCXj9XisvhTeD0OqlJGMeKxgXXtEdZWY1/CI0oEUbMotcX4p2mfg==',
    executableName: 'agent-browser',
    sha256: '2d066f18d715ef7e89eb5bd4026cd2a266e9532c9e1dcd07fe018bdf87183fc7',
  },
  'agent-browser-darwin-x64': {
    archiveUrl: 'https://registry.npmjs.org/@agent-browser/cli-darwin-x64/-/cli-darwin-x64-0.45.1.tgz',
    archiveSha512: 'p8oXKsVm0upt1GrE0tWNouL4PtrBpW3GI0vfhzACjF8hDodB8kvEdDLj22OrolLUy+Gl0SskbbtAaKQ/hAWYJg==',
    executableName: 'agent-browser',
    sha256: '8bedfd15ffc822f171ea835272d2afb0524489ecbf1204ea4d52d8c8dcf17e7b',
  },
  'agent-browser-linux-arm64': {
    archiveUrl: 'https://registry.npmjs.org/@agent-browser/cli-linux-arm64-gnu/-/cli-linux-arm64-gnu-0.45.1.tgz',
    archiveSha512: '9vX0bkQ/HbkJ5fkt/i2Yie2wM8uKZLE2jMn8PhhQwh/J8hTdSJu6yCmmmha2KJFHbefGtAfTu/AYk+8eN4T56A==',
    executableName: 'agent-browser',
    sha256: 'dfb777dc8730ed24ddbb9f832265307d3027c302660a04bd6c83f60fc7dc78c3',
  },
  'agent-browser-linux-musl-arm64': {
    archiveUrl: 'https://registry.npmjs.org/@agent-browser/cli-linux-arm64-musl/-/cli-linux-arm64-musl-0.45.1.tgz',
    archiveSha512: '5nwemF2F+afFQLzGoK4q+M0KeyU/tbgA9eTWkOizjWPVDj8V8WWLygJHGeBY8t6ewsn9xqnVIy3UoDdZnzaiaQ==',
    executableName: 'agent-browser',
    sha256: 'e3557e14509dcdb6cbdc18d8c740a1dd95470e185d54ee555aea28c2164d8c5d',
  },
  'agent-browser-linux-musl-x64': {
    archiveUrl: 'https://registry.npmjs.org/@agent-browser/cli-linux-x64-musl/-/cli-linux-x64-musl-0.45.1.tgz',
    archiveSha512: 'pNTzP0ISDf6u1jhoyqTM9ISfeFp/nE29fx3paYp52kugjG4TiB6dbPAkwX/Dk33rotxGBuUw4+4cp7p+hBDB3A==',
    executableName: 'agent-browser',
    sha256: '34c35e3092926ac095dc36a1772980463a1d10012d2a93699bc253869b013a55',
  },
  'agent-browser-linux-x64': {
    archiveUrl: 'https://registry.npmjs.org/@agent-browser/cli-linux-x64-gnu/-/cli-linux-x64-gnu-0.45.1.tgz',
    archiveSha512: 'Qx8QtvN/t893L5IlOCPhM5N36k0687ER++Ha+z/80i7k9WiFbEwYM/uPbBuJIRntuoc6mHI5TSxeBNFm4RaQvA==',
    executableName: 'agent-browser',
    sha256: '02a8212b11c45807eea77cee4dd3cd394f5b7574106d3b7f9d289fc23b934603',
  },
  'agent-browser-win32-x64.exe': {
    archiveUrl: 'https://registry.npmjs.org/@agent-browser/cli-win32-x64-msvc/-/cli-win32-x64-msvc-0.45.1.tgz',
    archiveSha512: '9sarQzsBXqY5RqMi1ub+8IdPe6vHQMH9WaLEr3LQt2hnddsIV81EKLtXkhriAH9NbA36OWk4kb7VgTu9zs2Ydw==',
    executableName: 'agent-browser.exe',
    sha256: 'a90d64f8b010b0fcba570b4835ccbf8e5b6ca3b0ac9bc325ecb03fa96b19fa29',
  },
} as const;

export interface AgentBrowserInvocation {
  readonly command: string;
  readonly source: 'managed' | 'path';
  readonly version: string;
}

export type AgentBrowserDetection = {
  readonly available: true;
  readonly invocation: AgentBrowserInvocation;
} | {
  readonly available: false;
  readonly reason: string;
};

export interface ManagedAgentBrowserEnvironment {
  readonly platform?: NodeJS.Platform;
  readonly arch?: string;
  readonly musl?: boolean;
}

export interface ReviewedAgentBrowserAsset {
  readonly name: keyof typeof REVIEWED_ASSETS;
  readonly sha256: string;
  readonly archiveUrl: string;
  readonly archiveSha512: string;
  readonly executableName: 'agent-browser' | 'agent-browser.exe';
}

export function resolveReviewedAgentBrowserAsset(
  platform: NodeJS.Platform,
  arch: string,
  musl = false,
): ReviewedAgentBrowserAsset | undefined {
  const normalizedArch = arch === 'x86_64' ? 'x64' : arch === 'aarch64' ? 'arm64' : arch;
  let name: string;
  if (platform === 'darwin' && (normalizedArch === 'arm64' || normalizedArch === 'x64')) {
    name = `agent-browser-darwin-${normalizedArch}`;
  } else if (platform === 'linux' && (normalizedArch === 'arm64' || normalizedArch === 'x64')) {
    name = `agent-browser-linux-${musl ? 'musl-' : ''}${normalizedArch}`;
  } else if (platform === 'win32' && (normalizedArch === 'x64' || normalizedArch === 'arm64')) {
    name = 'agent-browser-win32-x64.exe';
  } else {
    return undefined;
  }
  if (!Object.hasOwn(REVIEWED_ASSETS, name)) return undefined;
  const reviewedName = name as keyof typeof REVIEWED_ASSETS;
  return { name: reviewedName, ...REVIEWED_ASSETS[reviewedName] };
}

export function managedAgentBrowserDirectory(runtime: AgentRuntime): string {
  return joinRuntimePath(
    runtime.storage('agent').root,
    managedAgentBrowserRelativeDirectory(),
  );
}

export async function managedAgentBrowserExecutable(
  runtime: AgentRuntime,
  environment: ManagedAgentBrowserEnvironment = {},
): Promise<string | undefined> {
  const asset = await reviewedAssetForRuntime(runtime, environment);
  if (!asset) return undefined;
  return (await findManagedInstallation(runtime, asset)).command;
}

export async function inspectAgentBrowserRuntime(
  runtime: AgentRuntime,
  environment: ManagedAgentBrowserEnvironment = {},
  signal?: AbortSignal,
): Promise<AgentBrowserDetection> {
  throwIfAborted(signal);
  const cacheable = isDefaultEnvironment(environment);
  const cached = cacheable ? unavailableDetectionCache.get(runtime) : undefined;
  if (cached && cached.expiresAt > Date.now()) return cached.detection;
  if (cached) unavailableDetectionCache.delete(runtime);
  const failures: string[] = [];
  const asset = await reviewedAssetForRuntime(runtime, environment, signal);
  throwIfAborted(signal);
  const managed = asset === undefined
    ? { command: undefined, reason: undefined }
    : await findManagedInstallation(runtime, asset);
  const candidates = [
    ...(managed.command === undefined
      ? []
      : [{ command: managed.command, source: 'managed' as const }]),
    { command: 'agent-browser', source: 'path' as const },
  ];
  if (managed.reason !== undefined) failures.push(`managed: ${managed.reason}`);

  for (const candidate of candidates) {
    throwIfAborted(signal);
    const result = await execute(runtime, candidate.command, ['--version'], PROBE_TIMEOUT_MS, signal);
    throwIfAborted(signal);
    if (successful(result)) {
      const version = parseAgentBrowserVersion(`${result.stdout}\n${result.stderr}`);
      if (version === MANAGED_AGENT_BROWSER_VERSION) {
        unavailableDetectionCache.delete(runtime);
        return {
          available: true,
          invocation: { command: candidate.command, source: candidate.source, version },
        };
      }
      failures.push(version === undefined
        ? `${candidate.source}: did not report an agent-browser semantic version`
        : `${candidate.source}: version ${version} does not match reviewed ${MANAGED_AGENT_BROWSER_VERSION}`);
      continue;
    }
    failures.push(`${candidate.source}: ${resultDiagnostic(result)}`);
  }

  const detail = failures.length > 0
    ? ` (${sanitizeDiagnostic(failures.join('; ')).slice(0, 320)})`
    : '';
  const detection: AgentBrowserDetection = {
    available: false,
    reason: `agent-browser is unavailable${detail}. Use /dependencies or install agent-browser on PATH.`,
  };
  if (cacheable) {
    unavailableDetectionCache.set(runtime, {
      expiresAt: Date.now() + NEGATIVE_DETECTION_CACHE_MS,
      detection,
    });
  }
  return detection;
}

export function invalidateAgentBrowserRuntimeCache(runtime: AgentRuntime): void {
  unavailableDetectionCache.delete(runtime);
}

export async function installManagedAgentBrowser(
  runtime: AgentRuntime,
  onStatus: (message: string) => void = () => {},
  environment: ManagedAgentBrowserEnvironment = {},
): Promise<AgentBrowserDetection> {
  if (!hasManagedTarget(runtime, environment)) {
    return unavailable(`Managed agent-browser ${MANAGED_AGENT_BROWSER_VERSION} installation is available only for host runtimes; preinstall the reviewed CLI on the target runtime PATH.`);
  }
  const platform = environment.platform ?? process.platform;
  const arch = environment.arch ?? process.arch;
  const asset = await reviewedAssetForRuntime(runtime, { ...environment, platform, arch });
  if (!asset) {
    return unavailable(`Managed agent-browser ${MANAGED_AGENT_BROWSER_VERSION} is unavailable for ${platform}-${arch}; install a compatible CLI on PATH.`);
  }

  const sessionStorage = runtime.storage('session');
  const agentStorage = runtime.storage('agent');
  const archiveRelativePath = `browser/install-${randomUUID()}.tgz`;
  const archivePath = joinRuntimePath(sessionStorage.root, archiveRelativePath);
  const platformArchiveRelativePath = `browser/install-${randomUUID()}-platform.tgz`;
  const platformArchivePath = joinRuntimePath(sessionStorage.root, platformArchiveRelativePath);
  const packageRelativePath = `${managedAgentBrowserInstallationsRelativeDirectory()}/${randomUUID()}`;
  const packagePath = joinRuntimePath(agentStorage.root, packageRelativePath);
  const executablePath = joinRuntimePath(packagePath, 'bin', asset.executableName);
  let installationReady = false;
  let packageTouched = false;

  try {
    await sessionStorage.mkdir('browser', { recursive: true });
    for (const archive of [
      { label: 'agent-browser', relativePath: archiveRelativePath, url: ARCHIVE_URL, sha512: ARCHIVE_SHA512_BASE64 },
      { label: asset.name, relativePath: platformArchiveRelativePath, url: asset.archiveUrl, sha512: asset.archiveSha512 },
    ]) {
      onStatus(`Downloading reviewed ${archive.label} ${MANAGED_AGENT_BROWSER_VERSION} package...`);
      const downloaded = await execute(runtime, 'curl', [
        '--proto',
        '=https',
        '--tlsv1.2',
        '--fail',
        '--silent',
        '--show-error',
        '--location',
        '--max-filesize',
        String(MAX_ARCHIVE_BYTES),
        archive.url,
        '--output',
        joinRuntimePath(sessionStorage.root, archive.relativePath),
      ], DOWNLOAD_TIMEOUT_MS);
      if (!successful(downloaded)) {
        return unavailable(`Failed to download ${archive.label}: ${resultDiagnostic(downloaded)}`);
      }

      const content = await sessionStorage.readFile(archive.relativePath);
      if (content.byteLength > MAX_ARCHIVE_BYTES) {
        return unavailable(`The ${archive.label} archive exceeded ${MAX_ARCHIVE_BYTES} bytes; refusing to extract it.`);
      }
      const archiveDigest = createHash('sha512').update(content).digest('base64');
      if (archiveDigest !== archive.sha512) {
        return unavailable(`The ${archive.label} archive did not match the reviewed SHA-512 integrity; refusing to extract it.`);
      }
    }

    onStatus(`Extracting agent-browser ${MANAGED_AGENT_BROWSER_VERSION} in Felan agent storage...`);
    packageTouched = true;
    await agentStorage.mkdir(managedAgentBrowserInstallationsRelativeDirectory(), { recursive: true });
    await agentStorage.mkdir(packageRelativePath, { recursive: true });
    const extracted = await execute(runtime, 'tar', [
      '-xzf',
      archivePath,
      '-C',
      packagePath,
      '--strip-components=1',
    ], EXTRACT_TIMEOUT_MS);
    if (!successful(extracted)) {
      return unavailable(`Failed to extract the reviewed agent-browser package: ${resultDiagnostic(extracted)}`);
    }

    const packageMetadata = await readManagedFile(agentStorage, `${packageRelativePath}/package.json`);
    if (!packageMetadata) return unavailable('The extracted agent-browser package has no readable package.json.');
    if (packageVersion(packageMetadata) !== MANAGED_AGENT_BROWSER_VERSION) {
      return unavailable(`The extracted package did not report agent-browser ${MANAGED_AGENT_BROWSER_VERSION}.`);
    }
    const skill = await readManagedFile(agentStorage, `${packageRelativePath}/skill-data/core/SKILL.md`);
    if (!skill || skill.byteLength === 0) {
      return unavailable('The extracted agent-browser package is missing its version-matched core skill.');
    }
    await agentStorage.mkdir(`${packageRelativePath}/bin`, { recursive: true });
    const platformExtracted = await execute(runtime, 'tar', [
      '-xzf',
      platformArchivePath,
      '-C',
      joinRuntimePath(packagePath, 'bin'),
      '--strip-components=2',
      `package/bin/${asset.executableName}`,
    ], EXTRACT_TIMEOUT_MS);
    if (!successful(platformExtracted)) {
      return unavailable(`Failed to extract the reviewed ${asset.name} package: ${resultDiagnostic(platformExtracted)}`);
    }
    const executable = await readManagedFile(agentStorage, `${packageRelativePath}/bin/${asset.executableName}`);
    if (!executable) return unavailable(`The extracted package is missing ${asset.executableName}.`);
    const executableDigest = createHash('sha256').update(executable).digest('hex');
    if (executableDigest !== asset.sha256) {
      return unavailable(`The extracted ${asset.name} did not match the reviewed SHA-256 digest.`);
    }

    if (platform !== 'win32') {
      const chmod = await execute(runtime, 'chmod', ['755', executablePath], PROBE_TIMEOUT_MS);
      if (!successful(chmod)) {
        return unavailable(`The managed agent-browser executable could not be made executable: ${resultDiagnostic(chmod)}`);
      }
    }

    onStatus('Verifying the managed agent-browser CLI and bundled skills...');
    const verified = await execute(runtime, executablePath, ['--version'], PROBE_TIMEOUT_MS);
    if (!successful(verified)) {
      return unavailable(`Managed agent-browser could not be verified: ${resultDiagnostic(verified)}`);
    }
    const version = parseAgentBrowserVersion(`${verified.stdout}\n${verified.stderr}`);
    if (version !== MANAGED_AGENT_BROWSER_VERSION) {
      return unavailable(`Managed agent-browser reported ${version ?? 'no version'} instead of ${MANAGED_AGENT_BROWSER_VERSION}.`);
    }

    await agentStorage.writeFile(
      `${packageRelativePath}/${INSTALL_MARKER}`,
      new TextEncoder().encode(`${JSON.stringify(installMarker(asset))}\n`),
    );
    installationReady = true;
    invalidateAgentBrowserRuntimeCache(runtime);

    return {
      available: true,
      invocation: { command: executablePath, source: 'managed', version },
    };
  } catch (error) {
    return unavailable(`Managed agent-browser installation failed: ${sanitizeDiagnostic(errorMessage(error))}`);
  } finally {
    await sessionStorage.remove(archiveRelativePath).catch(() => {});
    await sessionStorage.remove(platformArchiveRelativePath).catch(() => {});
    if (!installationReady && packageTouched) {
      await agentStorage.remove(packageRelativePath, { recursive: true }).catch(() => {});
    }
  }
}

async function reviewedAssetForRuntime(
  runtime: AgentRuntime,
  environment: ManagedAgentBrowserEnvironment,
  signal?: AbortSignal,
): Promise<ReviewedAgentBrowserAsset | undefined> {
  if (!hasManagedTarget(runtime, environment)) return undefined;
  const platform = environment.platform ?? process.platform;
  const arch = environment.arch ?? process.arch;
  const musl = environment.musl ?? (platform === 'linux' && await isMuslRuntime(runtime, signal));
  return resolveReviewedAgentBrowserAsset(platform, arch, musl);
}

async function isMuslRuntime(runtime: AgentRuntime, signal?: AbortSignal): Promise<boolean> {
  const result = await execute(runtime, 'ldd', ['--version'], PROBE_TIMEOUT_MS, signal);
  if (result instanceof Error) return false;
  return `${result.stdout}\n${result.stderr}`.toLowerCase().includes('musl');
}

async function findManagedInstallation(
  runtime: AgentRuntime,
  asset: ReviewedAgentBrowserAsset,
): Promise<{ readonly command?: string; readonly reason?: string }> {
  const storage = runtime.storage('agent');
  const installationsRelativePath = managedAgentBrowserInstallationsRelativeDirectory();
  let files: string[];
  try {
    files = await storage.listFiles(installationsRelativePath, { recursive: true });
  } catch {
    return { reason: 'no verified managed installation was found' };
  }
  const installationIds = files
    .map((path) => path.replace(/\\/gu, '/'))
    .map((path) => /^([0-9a-f-]{36})\/\.felan-install\.json$/iu.exec(path)?.[1])
    .filter((value): value is string => value !== undefined)
    .sort();
  let firstFailure: string | undefined;
  for (const installationId of installationIds) {
    const packageRelativePath = `${installationsRelativePath}/${installationId}`;
    const failure = await managedInstallationFailure(runtime, asset, packageRelativePath);
    if (failure === undefined) {
      return {
        command: joinRuntimePath(storage.root, packageRelativePath, 'bin', asset.executableName),
      };
    }
    firstFailure ??= failure;
  }
  return { reason: firstFailure ?? 'no verified managed installation was found' };
}

async function managedInstallationFailure(
  runtime: AgentRuntime,
  asset: ReviewedAgentBrowserAsset,
  packageRelativePath: string,
): Promise<string | undefined> {
  const storage = runtime.storage('agent');
  const marker = await readManagedFile(storage, `${packageRelativePath}/${INSTALL_MARKER}`);
  if (!marker || !matchesInstallMarker(marker, asset)) return 'reviewed installation marker is missing or invalid';

  const packageMetadata = await readManagedFile(storage, `${packageRelativePath}/package.json`);
  if (!packageMetadata || packageVersion(packageMetadata) !== MANAGED_AGENT_BROWSER_VERSION) {
    return 'package metadata is missing or has the wrong version';
  }
  const skill = await readManagedFile(storage, `${packageRelativePath}/skill-data/core/SKILL.md`);
  if (!skill || skill.byteLength === 0) return 'version-matched core skill is missing';
  const executable = await readManagedFile(storage, `${packageRelativePath}/bin/${asset.executableName}`);
  if (!executable) return `${asset.executableName} is missing`;
  const digest = createHash('sha256').update(executable).digest('hex');
  return digest === asset.sha256 ? undefined : `${asset.name} failed its reviewed SHA-256 check`;
}

function installMarker(asset: ReviewedAgentBrowserAsset): Record<string, unknown> {
  return {
    schemaVersion: 1,
    package: 'agent-browser',
    version: MANAGED_AGENT_BROWSER_VERSION,
    archiveSha512: ARCHIVE_SHA512_BASE64,
    platformArchiveSha512: asset.archiveSha512,
    asset: asset.name,
    assetSha256: asset.sha256,
  };
}

function matchesInstallMarker(content: Uint8Array, asset: ReviewedAgentBrowserAsset): boolean {
  try {
    const parsed = JSON.parse(new TextDecoder().decode(content)) as unknown;
    if (!isRecord(parsed)) return false;
    const expected = installMarker(asset);
    return Object.entries(expected).every(([key, value]) => parsed[key] === value);
  } catch {
    return false;
  }
}

function managedAgentBrowserRelativeDirectory(): string {
  return `browser/agent-browser-${MANAGED_AGENT_BROWSER_VERSION}`;
}

function managedAgentBrowserInstallationsRelativeDirectory(): string {
  return `${managedAgentBrowserRelativeDirectory()}/installs`;
}

function hasManagedTarget(
  runtime: AgentRuntime,
  environment: ManagedAgentBrowserEnvironment,
): boolean {
  return runtime.kind === 'host'
    || (environment.platform !== undefined && environment.arch !== undefined);
}

function isDefaultEnvironment(environment: ManagedAgentBrowserEnvironment): boolean {
  return environment.platform === undefined
    && environment.arch === undefined
    && environment.musl === undefined;
}

async function readManagedFile(
  storage: ReturnType<AgentRuntime['storage']>,
  path: string,
): Promise<Uint8Array | undefined> {
  try {
    return await storage.readFile(path);
  } catch {
    return undefined;
  }
}

function packageVersion(content: Uint8Array): string | undefined {
  try {
    const parsed = JSON.parse(new TextDecoder().decode(content)) as unknown;
    return isRecord(parsed) && typeof parsed.version === 'string' ? parsed.version : undefined;
  } catch {
    return undefined;
  }
}

async function execute(
  runtime: AgentRuntime,
  command: string,
  args: readonly string[],
  timeout: number,
  signal?: AbortSignal,
): Promise<ExecResult | Error> {
  try {
    return await runtime.exec(command, args, {
      cwd: runtime.cwd,
      timeout,
      ...(signal === undefined ? {} : { signal }),
    });
  } catch (error) {
    return error instanceof Error ? error : new Error(String(error));
  }
}

function throwIfAborted(signal: AbortSignal | undefined): void {
  if (signal?.aborted) throw new Error('agent-browser detection aborted');
}

function successful(result: ExecResult | Error): result is ExecResult {
  return !(result instanceof Error) && !result.killed && result.code === 0;
}

function unavailable(reason: string): AgentBrowserDetection {
  return { available: false, reason: sanitizeDiagnostic(reason) };
}

function resultDiagnostic(result: ExecResult | Error): string {
  if (result instanceof Error) return sanitizeDiagnostic(result.message);
  if (result.killed) return 'command timed out or was terminated';
  return sanitizeDiagnostic(result.stderr || result.stdout || `command exited with code ${result.code}`);
}

function parseAgentBrowserVersion(output: string): string | undefined {
  return output.match(/(?:^|\s)agent-browser\s+v?(\d+\.\d+\.\d+)(?=\s|$)/iu)?.[1];
}

function sanitizeDiagnostic(value: string): string {
  const normalized = value
    .replace(/\u001b\[[0-?]*[ -/]*[@-~]/gu, '')
    .replace(/[\u0000-\u001f\u007f]/gu, ' ')
    .replace(/\s+/gu, ' ')
    .trim();
  return normalized.slice(0, 700) || 'no diagnostic output';
}

function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}
