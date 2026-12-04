import { keys, load, markdown, renderLinks, theme, tui, writeCases } from '../../felan-tui-view/cases/hyperlinks-support.mjs';

const { createGenericTuiDriver } = await load('tui/generic-ui');
const { FELAN_VERSION } = await load('version');
const width = 80;
const script = [{ hyperlinks: true }, { hyperlinks: false }, '\r'];
const renders = [];
const driver = createGenericTuiDriver({
  custom(factory) {
    return new Promise(resolve => {
      const component = factory(tui, theme, keys, resolve);
      renders.push(renderLinks(component, false, width));
      for (const step of script) {
        if (typeof step === 'string') component.handleInput(step);
        else renders.push(renderLinks(component, step.hyperlinks, width));
      }
      renders.push(null);
    });
  },
});
const result = await driver.display(markdown, new AbortController().signal);
writeCases(new URL('hyperlinks.jsonl', import.meta.url), [{ name: 'generic-form-links', kind: 'display', message: markdown, width, height: tui.terminal.rows,
  theme: theme.name, version: FELAN_VERSION, overlay: null, script, renders, calls: [], notices: [], progress: [], result: { value: result ?? null } }]);
