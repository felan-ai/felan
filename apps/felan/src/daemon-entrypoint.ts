import { readFile } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import { resolve, join } from 'node:path';
import type { HostCompositionInfo } from '@felan-ai/daemon/host-config';
import type { DaemonTarget } from '@felan-ai/daemon/client';
import { FELAN_VERSION } from './version.js';

export function resolveInstalledDaemonEntrypoint(): string {
  return fileURLToPath(import.meta.resolve('@felan-ai/felan/daemon-host'));
}

export interface InstalledClientBuild {
  readonly daemonVersion: string;
  readonly composition: HostCompositionInfo;
}

/** Reads the build on disk now, which differs from this process's loaded modules after an in-place upgrade. */
export async function resolveInstalledClientBuild(target: DaemonTarget, hostConfigPath?: string): Promise<InstalledClientBuild> {
  const [felanVersion, daemonVersion] = await Promise.all([
    readPackageVersion(new URL('../package.json', import.meta.url)),
    readPackageVersion(new URL('../package.json', import.meta.resolve('@felan-ai/daemon/version'))),
  ]);
  return { daemonVersion, composition: await resolveClientHostComposition(target, hostConfigPath, felanVersion) };
}

async function readPackageVersion(url: URL): Promise<string> {
  const { version } = JSON.parse(await readFile(url, 'utf8')) as { version?: unknown };
  if (typeof version !== 'string') throw new Error(`Package manifest ${fileURLToPath(url)} has no version.`);
  return version;
}

export async function resolveClientHostComposition(target: DaemonTarget, hostConfigPath?: string,
  felanVersion = FELAN_VERSION): Promise<HostCompositionInfo> {
  const { loadHostConfig, resolveHostComposition } = await import('@felan-ai/daemon/host-config');
  const agentDir = target.kind === 'production' ? resolve(target.agentDir) : join(resolve(target.directory), 'agent');
  const manager = { packageName: '@felan-ai/felan', version: felanVersion, resolveFrom: import.meta.url,
    resolveProvider: (specifier: string) => import.meta.resolve(specifier),
    packagedDefaultPath: fileURLToPath(new URL('./host.json', import.meta.url)) };
  const config = await loadHostConfig({ agentDir, ...(hostConfigPath ? { explicitPath: hostConfigPath } : {}), packagedDefaultPath: manager.packagedDefaultPath });
  const { managerPackage, managerVersion, providerDigest, configDigest } = await resolveHostComposition(config, manager);
  return { managerPackage, managerVersion, providerDigest, configDigest };
}
