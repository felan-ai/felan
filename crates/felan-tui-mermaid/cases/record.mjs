import { createRequire } from 'node:module';
import { readFileSync, realpathSync, writeFileSync } from 'node:fs';
import { pathToFileURL } from 'node:url';
import { resolve } from 'node:path';
import { groups, header } from './inputs.mjs';

if (process.versions.node.split('.')[0] !== '22') throw new Error('Use Node 22 to record');
const here = new URL('./', import.meta.url);
const root = process.argv[3] ? pathToFileURL(`${resolve(process.argv[3])}/`) : new URL('../../../', here);
const app = new URL('original/apps/felan/', root);
const pi = pathToFileURL(realpathSync(new URL('node_modules/@earendil-works/pi-coding-agent/dist/index.js', app)));
const requirePi = createRequire(pi);
const chalk = (await import(pathToFileURL(requirePi.resolve('chalk')))).default;
chalk.level = 1;
const { setThemeInstance } = await import(new URL('modes/interactive/theme/theme.js', pi));
const { setCapabilities, Marked } = await import(pathToFileURL(requirePi.resolve('@earendil-works/pi-tui')));
const { createMermaidMarkdownTransformer } = await import(new URL('modes/interactive/components/mermaid.js', pi));
const { bundledClientThemes } = await import(new URL('dist/tui/theme.js', app));
const lovely = pathToFileURL(requirePi.resolve('lovely-mermaid'));
const { render, diagramKind, toAnsi, sourceBox } = await import(lovely);
const { stringWidth } = await import(new URL('width.js', lovely));
const docs = name => readFileSync(new URL(`../${name}.md`, lovely), 'utf8');
const cases = [];
for (const [kind, inputs] of Object.entries(groups)) {
  for (const [name, body] of Object.entries(inputs)) {
    const source = /^(---|flowchart |graph |pie showData|gitGraph TB:)/.test(body) ? body : `${header[kind]}\n${body}`;
    cases.push({ name: `${kind}/${name}`, kind, source });
  }
  cases.push({ name: `${kind}/header-only`, kind, source: header[kind] });
  cases.push({ name: `${kind}/invalid`, kind, source: `${header[kind]}\n[???` });
}
for (const name of ['README', 'CHANGELOG']) {
  const code = [...docs(name).matchAll(/```(?:ts|mermaid)\n([\s\S]*?)^```/gm)].flatMap(([, body]) =>
    [...body.matchAll(/\brender\(('(?:[^'\\]|\\.)*')\)/g)].map(([, literal]) =>
      literal.slice(1, -1).replaceAll('\\n', '\n').replaceAll('\\"', '"')));
  code.forEach((source, i) => cases.push({ name: `${name}/${i + 1}`, kind: diagramKind(source), source }));
}

const fence = src => `\`\`\`mermaid\n${src}\n\`\`\`\n`;
const flow = fence('flowchart LR\nOne[Source] --> Two[Target]');
const seq = fence('sequenceDiagram\nA->>B: Request');
const markdownCases = {
  empty: '',
  prose: 'Some **text** and `diagram`\n\nNo diagram.\n',
  several: `Intro\n\n${flow}\nMiddle\n\n${seq}\nEnd\n`,
  list: `- Item\n\n${flow.split('\n').map(line => line && `  ${line}`).join('\n')}`,
  quote: flow.split('\n').map(line => line && `> ${line}`).join('\n'),
  tilde: '~~~ MeRmAiD extra\r\nflowchart LR\r\nA --> B\r\n~~~\r\n',
  cut: '```mermaid\nflowchart TD\nA[Start --> B',
  unmatched: '```mermaid\nsequenceDiagram\nA->>B: Hello\n',
  unknown: fence('graphical TD\nA --> B'),
  backticks: '````mermaid\nflowchart TD\nA["` and ``"]\n````\n',
  otherLanguage: '```text\nflowchart TD\nA --> B\n```\n',
  width: fence('flowchart LR\nA[This long label takes up more space] --> B[This one does too]'),
  typeUser: flow,
  typeSummary: flow,
  typeThinking: flow,
  // Documents that show whether a second lexer cuts the same blocks: tabs, line endings, fences.
  tabInBlock: '```mermaid\nflowchart LR\n\tA --> B\n```\n\nafter\ttab\n',
  tabList: '- Item\n\t```mermaid\n\tflowchart LR\n\tA --> B\n\t```\n- Next\n',
  tabCode: `\tindented code\n\n${fence('pie\n\t"a" : 1')}`,
  table: `| a\t| b |\n|---|---|\n| 1 | 2 |\n\n${fence('flowchart TD\nA\t--> B')}`,
  crlf: 'text\r\n\r\n```mermaid\r\nflowchart LR\r\nA --> B\r\n```\r\ntail\r\n',
  indentedFence: '   ```Mermaid\n   flowchart LR\n   C --> D\n   ```\n',
  longerClose: '~~~mermaid\nflowchart LR\nA --> B\n~~~~\n\ntail',
  heading: `# Title\n${flow}***\n${seq}`,
  html: `<details>\n\n${flow}\n</details>\n\n${seq}`,
  tabFence: '\t```mermaid\n\tflowchart LR\n\tA --> B\n\t```\n\n  \t```mermaid\n  \tflowchart LR\n  \tC --> D\n  \t```\n',
};
for (const [name, markdown] of Object.entries(markdownCases)) {
  const messageType = name.startsWith('type') ? name.slice(4).toLowerCase() : 'assistant';
  cases.push({ name: `markdown/${name}`, kind: 'markdown', markdown, messageType });
}
cases.push({ name: 'unknown/blank', kind: 'unknown', source: '' });
cases.push({ name: 'unknown/header', kind: 'unknown', source: 'stateDiagramFoo\nA --> B' });

const widths = [20, 40, 80, 120, 200];
const parser = new Marked();
const themes = {};
const options = [];
for (const trueColor of [false, true]) {
  setCapabilities({ trueColor, hyperlinks: trueColor, images: null });
  for (const [name, theme] of bundledClientThemes()) {
    setThemeInstance(theme);
    const fg = role => theme.getFgAnsi(role).slice(2, -1);
    const [warnPrefix, warnSuffix] = theme.fg('warning', '__warning__').split('__warning__');
    themes[`${name}/${trueColor}`] = {
      border: fg('borderMuted'), text: fg('text'), edge: fg('accent'), edgeLabel: fg('text'),
      title: `1;${fg('accent')}`, warnPrefix, warnSuffix, hyperlinks: trueColor,
    };
    for (const mode of ['off', 'final', 'streaming']) {
      const transform = createMermaidMarkdownTransformer({ getMode: () => mode, theme });
      for (const isStreaming of [false, true]) for (const availableWidth of widths) {
        options.push({ name, trueColor, mode, isStreaming, availableWidth, transform });
      }
    }
  }
}
const opts = options.map(({ transform, ...opts }) => opts);
const rows = cases.map(test => {
  const { source, messageType = 'assistant' } = test;
  const markdown = test.markdown ?? fence(source);
  const tokens = parser.lexer(markdown).map(token => token.type === 'code'
    ? { raw: token.raw, lang: token.lang, source: token.text }
    : { raw: token.raw });
  const art = source === undefined ? undefined : render(source);
  const pool = [];
  let capabilities;
  const transforms = options.map(({ transform, trueColor, availableWidth, isStreaming }) => {
    if (capabilities !== trueColor) {
      capabilities = trueColor;
      setCapabilities({ trueColor, hyperlinks: trueColor, images: null });
    }
    const result = transform(markdown, { availableWidth, isStreaming, messageType });
    if (!pool.includes(result)) pool.push(result);
    return pool.indexOf(result);
  });
  return { ...test, art, tokens, ansi: art === undefined ? undefined : art === null ? null : toAnsi(art), pool, transforms };
});
const measuredWidths = ['\t', '🇦', '한', '한', '漢字', 'é', '👨‍👩‍👧', '👩🏾‍🔬', '🇬🇧', '1️⃣', '☔︎', '☔️', '­', '\u200b', 'a\t字', '가', 'क्ष', '\u{115f}', '\u{ff9e}', '\u{0600}a']
  .map(text => ({ text, width: stringWidth(text) }));
const boxes = ['flowchart LR\nA --> B', 'unknown\n	漢字 é 👨‍👩‍👧', ''].flatMap(source =>
  [undefined, 20, 40, 80, 120, 200].map(width => ({ source, width, art: sourceBox(source, width) })));
const output = process.argv[2] ?? new URL('recorded.jsonl', here);
writeFileSync(output, [JSON.stringify({ options: opts, themes, measuredWidths, boxes }), ...rows.map(row => JSON.stringify(row))].join('\n') + '\n');
console.log(`Recorded ${rows.filter(row => row.art !== undefined).length} render and ANSI outcomes, ${rows.length * opts.length} transforms, ${measuredWidths.length} widths and ${boxes.length} source boxes.`);
