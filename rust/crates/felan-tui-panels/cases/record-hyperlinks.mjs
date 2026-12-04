import { keys, load, markdown, renderLinks, theme, tui, writeCases } from '../../felan-tui-view/cases/hyperlinks-support.mjs';

const { PlanReview } = await load('tui/renderers/prewalk/plan-review');
const component = new PlanReview(tui, theme, keys, markdown, () => {});
component.focused = true;
const width = 80;
const steps = [false, true, false].map(hyperlinks => ({ hyperlinks, frame: renderLinks(component, hyperlinks, width) }));
component.dispose();
writeCases(new URL('hyperlinks.jsonl', import.meta.url), [{ name: 'plan-review-links', markdown, width, rows: tui.terminal.rows, steps }]);
