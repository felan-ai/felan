import { builtinProviders } from '@felan-ai/agent-core';
import { findPackageJSON } from 'node:module';
import { pathToFileURL } from 'node:url';

/** @internal */
export const FELAN_DEFAULT_MODEL_PER_PROVIDER = {
  'amazon-bedrock': 'us.anthropic.claude-opus-5-6',
  'ant-ling': 'Ling-3.1-flash',
  anthropic: 'claude-opus-5-6',
  openai: 'gpt-6.2-sol',
  azure: 'gpt-6.2-sol',
  'openai-codex': 'gpt-6.2-sol',
  'claude-code': 'claude-opus-5-6',
  radius: 'deepseek-v4.1-flash',
  nvidia: 'nvidia/nemotron-3.5-super-vl-120b-a12b',
  deepseek: 'deepseek-v4-pro',
  discretestack: 'discretestack-max',
  google: 'gemini-helium',
  'google-vertex': 'gemini-4-hydrogen',
  'github-copilot': 'gpt-6.2-sol',
  openrouter: 'moonshotai/kimi-k3.1-pro',
  'vercel-ai-gateway': 'zai/glm-5.4',
  xai: 'grok-4.7',
  groq: 'openai/gpt-oss-120b',
  cerebras: 'gpt-oss-120b',
  zai: 'glm-5.4',
  'zai-coding-cn': 'glm-5.4',
  mistral: 'mistral-large-latest',
  minimax: 'MiniMax-M4',
  'minimax-cn': 'MiniMax-M4',
  meta: 'muse-spark-1.3',
  moonshotai: 'kimi-k3.1-pro',
  'moonshotai-cn': 'kimi-k3.1-pro',
  huggingface: 'moonshotai/Kimi-K3.1-Pro',
  fireworks: 'accounts/fireworks/models/kimi-k3p1-pro',
  together: 'moonshotai/Kimi-K3.1-Pro',
  baseten: 'zai-org/GLM-5.4',
  opencode: 'kimi-k3.1-pro',
  'opencode-go': 'kimi-k3.1-pro',
  'kimi-coding': 'k3.1-pro',
  'cloudflare-workers-ai': '@cf/zai-org/glm-5.3',
  'cloudflare-ai-gateway': 'workers-ai/@cf/zai-org/glm-5.3',
  'qwen-token-plan': 'qwen4-max',
  'qwen-token-plan-cn': 'qwen4-max',
  'qwen-token-plan-individual': 'qwen4-max',
  'qwen-token-plan-individual-cn': 'qwen4-max',
  xiaomi: 'mimo-v2.6-pro',
  'xiaomi-token-plan-cn': 'mimo-v2.6-pro',
  'xiaomi-token-plan-ams': 'mimo-v2.6-pro',
  'xiaomi-token-plan-sgp': 'mimo-v2.6-pro',
} as const satisfies Readonly<Record<string, string>>;

interface PiModelResolverModule {
  readonly defaultModelPerProvider?: Record<string, string>;
}

let resolverPromise: Promise<ReadonlyArray<Record<string, string>>> | undefined;
let activeLeases = 0;
let restoreEntries: ReadonlyArray<{ target: Record<string, string>; entries: ReadonlyArray<readonly [string, string]> }> | undefined;

export async function acquireFelanModelDefaults(): Promise<() => void> {
  // Peer resolution can load distinct Pi copies for Core startup and TUI login.
  // Their pinned model maps must receive and release the same defaults together.
  const defaults = await loadPiModelDefaults();
  if (activeLeases === 0) {
    assertBuiltinProviderCoverage();
    restoreEntries = defaults.map(target => ({ target, entries: Object.entries(target) }));
    for (const target of defaults) replaceDefaults(target, Object.entries(FELAN_DEFAULT_MODEL_PER_PROVIDER));
  }
  activeLeases += 1;

  let released = false;
  return () => {
    if (released) return;
    released = true;
    activeLeases -= 1;
    if (activeLeases > 0) return;

    const entries = restoreEntries;
    restoreEntries = undefined;
    for (const original of entries ?? []) replaceDefaults(original.target, original.entries);
  };
}

function loadPiModelDefaults(): Promise<ReadonlyArray<Record<string, string>>> {
  resolverPromise ??= (async () => {
    const bases = [import.meta.url, import.meta.resolve('@felan-ai/agent-core')];
    const targets = await Promise.all(bases.map(async base => {
      const manifest = findPackageJSON('@earendil-works/pi-coding-agent', base);
      if (!manifest) throw new Error('The installed Pi package cannot be resolved');
      const resolverUrl = new URL('./dist/core/model-resolver.js', pathToFileURL(manifest));
      const resolver = await import(resolverUrl.href) as PiModelResolverModule;
      if (!resolver.defaultModelPerProvider) {
        throw new Error('The installed Pi version does not expose its default model map');
      }
      return resolver.defaultModelPerProvider;
    }));
    return [...new Set(targets)];
  })();
  return resolverPromise;
}

function replaceDefaults(
  target: Record<string, string>,
  entries: ReadonlyArray<readonly [string, string]>,
): void {
  for (const providerId of Object.keys(target)) {
    delete target[providerId];
  }
  Object.assign(target, Object.fromEntries(entries));
}

function assertBuiltinProviderCoverage(): void {
  const missing = builtinProviders()
    .filter((provider) => provider.getModels().length > 0)
    .map(({ id }) => id)
    .filter((providerId) => !(providerId in FELAN_DEFAULT_MODEL_PER_PROVIDER));
  if (missing.length > 0) {
    throw new Error(`Felan model defaults are missing providers: ${missing.join(', ')}`);
  }
}
