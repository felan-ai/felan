export const original = [];
export const k4 = [];
export const full = [];

// The catalog runner requires an attachment before sending keys. This scenario starts without a model.
const message = 'retain this launch draft';
export const launchHistory = {
  id: 'v12c-launch-history',
  args: [message],
  async check({ screen, keys }) {
    await screen(pane => pane.includes('No model is available') && pane.includes(message), 'deferred launch draft');
    await keys('C-c');
    await screen(pane => !pane.includes(message), 'cleared draft');
    await keys('Up');
    await screen(pane => pane.includes(message), 'launch message recalled with Up');
    await keys('End', 'C-u');
    await screen(pane => !pane.includes(message), 'cleared recalled draft');
  },
};
