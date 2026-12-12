import { stripTerminalSequences, visibleWidth } from '@earendil-works/pi-tui';
import type { SetupStatus } from '@felan-ai/session-protocol';
import { expect, it, vi } from 'vitest';
import { DependencyStatusView } from '../src/dependency-status.js';
import { createClientKeybindings } from '../src/tui/keybindings.js';
import { bundledClientThemes, defaultClientTheme } from '../src/tui/theme.js';

type Dependency = SetupStatus['dependencies'][number];
const addon: Dependency = { id: 'rtk', label: 'RTK', description: 'Quiet commands', purpose: 'Shorter command output',
  enabled: true, available: false, installable: true, needsSetup: false, version: '0.45.0' };
const catalog = (dependencies: Dependency[], dependencyInstalls?: SetupStatus['dependencyInstalls']): SetupStatus => ({
  providers: [], credentials: [], dependencies, ...(dependencyInstalls ? { dependencyInstalls } : {}),
});
const theme = defaultClientTheme();
const keys = createClientKeybindings();
const visible = (view: DependencyStatusView, width = 115) => view.render(width).map(stripTerminalSequences);

it.each<[Partial<Dependency>, SetupStatus['dependencyInstalls'], string, string]>([
  [{ enabled: false, installing: true }, 'allow', '–', 'turned off'],
  [{ installing: true, available: true, source: 'managed' }, 'allow', '…', 'installing…'],
  [{ available: true, source: 'managed', installable: false }, 'allow', '✓', 'installed by Felan'],
  [{ available: true, source: 'path', installable: false }, 'allow', '✓', 'found on PATH'],
  [{ available: true, installable: false, failure: 'Ignored error' }, 'allow', '✓', 'nothing to install'],
  [{ available: true, failure: 'Ignored error' }, 'allow', '✓', 'ready'],
  [{ failure: 'Network error\nTry again', installable: false }, 'deny', '!', 'Network error Try again'],
  [{ installable: false, reason: 'Unsupported OS' }, 'ask', '○', 'unavailable: Unsupported OS'],
  [{ installable: false }, 'ask', '○', 'unavailable'],
  [{ installable: false, reason: 'Claude Code was not found on PATH.' }, 'deny', '○', 'unavailable: Claude Code was not found on PATH.'],
  [{ timing: 'first-use', installable: false, reason: 'Not found' }, 'deny', '○', 'not installed; installs are turned off for this host'],
  [{ timing: 'start' }, 'ask', '○', 'asks before installing'],
  [{ timing: 'start' }, undefined, '○', 'not installed'],
  [{ timing: 'first-use' }, 'allow', '○', 'installs on first use'],
  [{ timing: 'start' }, 'allow', '○', 'installs when Felan starts'],
  [{}, 'allow', '○', 'not installed'],
])('shows the first matching status for %j under %s', (changes, policy, glyph, phrase) => {
  const view = new DependencyStatusView(catalog([{ ...addon, ...changes }], policy), undefined, () => theme, keys, () => 20, vi.fn(), vi.fn());
  expect(visible(view).slice(0, 2)).toEqual(['Add-ons', `→ ${glyph} Shorter command output  RTK 0.45.0  ${phrase}`]);
});

it.each(['felan-light', 'felan-dark'])('aligns columns and fits single-line sanitized statuses at narrow widths with %s', name => {
  const colors = bundledClientThemes().get(name)!;
  const fallback: Dependency = { id: 'converter', label: '文書', description: '', enabled: true, available: false, installable: false, needsSetup: false,
    failure: 'Could not open\u0007\u001b[31m installer\n' + 'Long error '.repeat(20) };
  const view = new DependencyStatusView(catalog([addon, fallback]), undefined, () => colors, keys, () => 20, vi.fn(), vi.fn());
  const [, first, second] = visible(view, 100);
  expect(second).toMatch(/文書\s+文書\s+Could not open installer Long error/u);
  expect(visibleWidth(first!.split('not installed')[0]!)).toBe(visibleWidth(second!.split('Could')[0]!));
  const narrow = visible(view, 30);
  expect(narrow[2]).toMatch(/…$/u);
  expect(narrow.every(line => visibleWidth(line) <= 30 && !/[\n\u0007]/u.test(line))).toBe(true);
});

it('keeps focus by ID when the catalog is refreshed and scrolls the focused row into view', () => {
  const other = { ...addon, id: 'other', label: 'Other' };
  const render = vi.fn();
  const view = new DependencyStatusView(catalog([addon, other]), undefined, () => theme, keys, () => 3, render, vi.fn());
  expect(visible(view).find(line => line.includes('→'))).toContain('RTK');
  view.handleInput('\x1b[A');
  expect(visible(view).find(line => line.includes('→'))).toContain('Other');
  view.update(catalog([{ ...other, source: 'path', available: true }, addon]));
  expect(visible(view).find(line => line.includes('→'))).toContain('found on PATH');
  expect(render).toHaveBeenCalledTimes(2);
});
