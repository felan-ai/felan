import { execFile } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { promisify } from 'node:util';
import { describe, expect, it } from 'vitest';

const execFileAsync = promisify(execFile);
const fixture = fileURLToPath(new URL('./fixtures/daemon-startup-modules.mjs', import.meta.url));

interface StartupCensus {
  readonly moduleCount: number;
  readonly packages: readonly { readonly name: string; readonly modules: number }[];
  readonly typeboxVersions: readonly string[];
  readonly expectedTypeboxVersions: readonly string[];
  readonly insightsReportLoaded: boolean;
}

describe('packaged daemon startup modules', () => {
  it('keeps first-use libraries unloaded and stays within the module budget and TypeBox pins', async () => {
    const { stdout } = await execFileAsync(process.execPath, [fixture], {
      cwd: fileURLToPath(new URL('..', import.meta.url)),
      encoding: 'utf8', timeout: 30_000, maxBuffer: 1_048_576,
    });
    const census: StartupCensus = JSON.parse(stdout);
    const excludedPackages = new Set([
      'linkedom', 'turndown', '@mixmark-io/domino', '@mozilla/readability',
      '@modelcontextprotocol/client', '@modelcontextprotocol/core', 'zod',
    ]);
    const firstUsePackages = census.packages.map(entry => entry.name)
      .filter(name => excludedPackages.has(name) || name.startsWith('@supabase/'));

    expect(firstUsePackages, `First-use libraries loaded during packaged daemon startup: ${firstUsePackages.join(', ')}`)
      .toEqual([]);
    expect(census.insightsReportLoaded, '@felan-ai/ext-insights/generated/report-app.js loaded during packaged daemon startup')
      .toBe(false);
    expect(census.typeboxVersions, 'Loaded TypeBox versions must match the workspace and installed pi-coding-agent pins')
      .toEqual(census.expectedTypeboxVersions);

    const baseline = { date: '2026-12-18', modules: 2064 };
    const budget = Math.ceil(baseline.modules * 1.05);
    const topPackages = census.packages.slice(0, 10).map(entry => `${entry.name}: ${entry.modules}`).join('\n');
    expect(census.moduleCount,
      `Packaged daemon startup loaded ${census.moduleCount} non-builtin modules; budget is below ${budget}. `
      + `Baseline on ${baseline.date}: ${baseline.modules}.\nTop ten packages by module count:\n${topPackages}`)
      .toBeLessThan(budget);
  }, 45_000);
});
