import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { registerHooks } from 'node:module';

const application = JSON.parse(readFileSync(new URL('./application.json', import.meta.url), 'utf8'));
const thinkingModels = JSON.parse(readFileSync(new URL('./thinking-models.json', import.meta.url), 'utf8'));
const waitFor = text => ({ wait: { text, timeoutMs: 6500 } });
const settle = { wait: { settle: true, timeoutMs: 4500 } };
const thinkingPicker = [{ prompt: '/thinking' }, waitFor('ctrl+s set as default'), settle];

const keybindings = ['legacy-keybindings-trailing-comma', 'legacy-keybindings-array'].map(id => {
  const { legacy, keybindingsFile, warnings } = application.cases.find(row => row.name === id);
  return {
    id, legacyClientSettings: legacy, keybindingsFile,
    steps: [
      waitFor(warnings[0]), { checkpoint: 'startup-warning' },
      { keys: legacy ? 'F6' : 'C-l' }, waitFor('ctrl+s select for this session'), settle,
      { checkpoint: 'effective-binding' }, { keys: 'Escape' },
    ],
  };
});

export const scenarios = [...keybindings, {
  id: 'template-thinking-options',
  model: { extraModels: thinkingModels, settings: { defaultModel: 'effort-fixture', defaultThinkingLevel: 'low' } },
  steps: [
    ...thinkingPicker, { checkpoint: 'effort-options' },
    { text: 'xhigh' }, waitFor('Extra-high reasoning'), { keys: 'Enter' }, waitFor('Thinking level: xhigh'),
    { prompt: '/reload' }, waitFor('Reloaded extensions'), ...thinkingPicker, { checkpoint: 'after-reload' },
    { keys: 'Escape' }, settle, { prompt: '/model m1/toggle-fixture' }, waitFor('Model: toggle-fixture'),
    ...thinkingPicker, { checkpoint: 'toggle-options' }, { keys: 'Escape' },
  ],
}, {
  id: 'provider-oauth-method-label',
  steps: [
    { prompt: '/login openrouter' }, waitFor('Select authentication method for OpenRouter:'),
    settle, { checkpoint: 'methods' }, { keys: 'Escape' },
  ],
}];

const directory = new URL('../../../migration/tools/tui-compare/', import.meta.url);
const runner = new URL('run.mjs', directory).href;
const fixture = new URL('fixture.mjs', directory).href;
const catalog = new URL('scenarios/catalog.mjs', directory).href;

// Reuse the runner's sandbox, fixture ownership and shutdown without editing its shared catalog.
registerHooks({
  load(url, context, next) {
    const result = next(url, context);
    if (url !== runner && url !== fixture) return result;
    const source = result.source.toString();
    if (url === runner) {
      const line = "import { scenariosForHost } from './scenarios/catalog.mjs';";
      assert.equal(source.split(line).length, 2);
      return { ...result, source: source.replace(line, `
import { scenarios as terminalScenarios } from ${JSON.stringify(import.meta.url)};
import { scenariosForHost as sharedScenariosForHost } from ${JSON.stringify(catalog)};
const scenariosForHost = kind => [...sharedScenariosForHost(kind), ...terminalScenarios];`) };
    }
    const line = "  copyFileSync(host.file, join(agent, 'host.json'));";
    assert.equal(source.split(line).length, 2);
    return { ...result, source: source.replace(line, `${line}
  if (scenario.keybindingsFile !== undefined) {
    const client = join(rt, 'client');
    mkdirSync(client, { mode: 0o700 });
    writeFileSync(join(client, 'keybindings.json'), scenario.keybindingsFile, { flag: 'wx', mode: 0o600 });
    if (scenario.legacyClientSettings) writeFileSync(join(client, 'settings.json'),
      JSON.stringify(scenario.legacyClientSettings), { flag: 'wx', mode: 0o600 });
  }`) };
  },
});
