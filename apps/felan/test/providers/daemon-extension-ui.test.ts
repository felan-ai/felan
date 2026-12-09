import { expect, it, vi } from 'vitest';
import type { UiForm } from '@felan-ai/session-protocol';
import { CHROME_ACCESS_MESSAGE } from '@felan-ai/ext-browser/presentation';
import type { InteractionBroker } from '../../../daemon/src/daemon/broker.js';
import type { InteractionPresenterUi } from '../../src/client/presenters.js';
import { presentUiForm } from '../../src/client/ui.js';
import { createBrowserAuthorizationPresentation } from '../../src/providers/ui/extension-ui.js';
import { createGenericTuiDriver } from '../../src/tui/generic-ui.js';
import { sessionUiPort } from '../session-ui-fixture.js';

it('shows Chrome consent in the TUI as one selector with the origin, reason and access warning', async () => {
  let consent: UiForm | undefined;
  const request = vi.fn<InteractionBroker['request']>(async value => {
    if (value.kind === 'form') consent = value.form;
    return { state: 'answered', answer: { kind: 'form', actionId: 'once', outcome: 'submit', values: {} } };
  });
  const presentation = createBrowserAuthorizationPresentation({ openBrowserSetup: async () => {}, port: sessionUiPort({ request, canPresent: () => true, subscribeClients: () => () => {} },
    { kind: 'session', session: 'session', root: 'root' }) });
  expect(await presentation({} as Parameters<typeof presentation>[0])!.consent('https://example.com', 'Check the dashboard.', new AbortController().signal)).toBe('once');

  const select = vi.fn(async (_title: string, labels: readonly string[]) => labels[0]);
  const custom = vi.fn();
  const tui = createGenericTuiDriver({ select, custom, notify: vi.fn() } as unknown as InteractionPresenterUi);
  expect(await presentUiForm(consent!, tui, new AbortController().signal)).toMatchObject({ actionId: 'once', outcome: 'submit' });
  expect(select).toHaveBeenCalledOnce();
  expect(select).toHaveBeenCalledWith(`Authorize existing Chrome?\n\nhttps://example.com\n\nCheck the dashboard.\n\n${CHROME_ACCESS_MESSAGE}`,
    ['Allow once', 'Always allow', 'Deny'], expect.any(Object));
  expect(custom).not.toHaveBeenCalled();
});

it.each(['open', 'cancel'] as const)('opens Chrome setup only after an owner form submits open (%s)', async actionId => {
  const request = vi.fn<InteractionBroker['request']>(async () => ({ state: 'answered', answer: {
    kind: 'form', actionId, outcome: actionId === 'open' ? 'submit' : 'cancel', values: {},
  } }));
  const openBrowserSetup = vi.fn(async () => {});
  const presentation = createBrowserAuthorizationPresentation({ openBrowserSetup, port: sessionUiPort({ request, canPresent: () => true, subscribeClients: () => () => {} },
    { kind: 'session', session: 'session', root: 'root' }) });
  {
    const browser = presentation({} as Parameters<typeof presentation>[0])!;
    const signal = new AbortController().signal;
    expect(await browser.openSetup('/Applications/Chrome.app', signal)).toBe(actionId === 'open');
    expect(request).toHaveBeenCalledWith(expect.objectContaining({ kind: 'form', form: expect.objectContaining({
      actions: [{ id: 'open', label: 'Open Chrome settings', target: 'element', outcome: 'submit' },
        { id: 'cancel', label: 'Cancel', target: 'element', outcome: 'cancel' }],
    }) }), { kind: 'session', session: 'session', root: 'root' }, expect.objectContaining({ authority: 'owner' }));
    if (actionId === 'open') expect(openBrowserSetup).toHaveBeenCalledWith('/Applications/Chrome.app', signal);
    else expect(openBrowserSetup).not.toHaveBeenCalled();
  }
});
