import { keys, load, markdown, markdownTheme, renderLinks, theme, tui, writeCases } from './hyperlinks-support.mjs';

const { TranscriptAssistant } = await load('subagents/transcript-components');
const { presentFusionReviewDocument } = await load('tui/renderers/fusion');
const reply = text => ({ role: 'assistant', timestamp: 123, content: [{ type: 'text', text }] });
const message = reply(markdown);
const extended = reply(`${markdown}\n\nMore text after the table.`);
const widths = [40, 80, 120];
const rows = [];
for (const streaming of [false, true]) {
  const component = new TranscriptAssistant(message, false, markdownTheme, 1, () => theme, 'off', streaming);
  const steps = [false, true, false].map((hyperlinks, index) => {
    const update = streaming && index === 1 ? extended : undefined;
    if (update) component.updateContent(update, true);
    return { hyperlinks, update, frames: widths.map(width => renderLinks(component, hyperlinks, width)) };
  });
  rows.push({ name: streaming ? 'assistant-streaming-links' : 'assistant-final-links', message, streaming, widths, steps });
}

const document = markdown.replace('<https://example.test/auto>', 'https://example.test/auto')
  .replace('[Email the team](mailto:team@example.test)', 'team@example.test');
const element = { kind: 'document', id: 'review', revision: 1, title: 'Review model', fallback: 'Review model details.', markdown: document,
  actions: [{ id: 'close', label: 'Close', outcome: 'cancel', target: 'element' }] };
await presentFusionReviewDocument(element, { custom(factory) {
  const component = factory(tui, theme, keys, () => {});
  rows.push({ name: 'fusion-links', element, widths, rows: tui.terminal.rows, steps: [false, true, false].map(hyperlinks => ({ hyperlinks, frames: widths.map(width => renderLinks(component, hyperlinks, width)) })) });
} }, new AbortController().signal);
writeCases(new URL('hyperlinks.jsonl', import.meta.url), rows);
