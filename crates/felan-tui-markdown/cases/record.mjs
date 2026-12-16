import { readFileSync, readdirSync, writeFileSync } from 'node:fs';
import { resolve, relative } from 'node:path';
import { fileURLToPath } from 'node:url';

if (process.version !== 'v22.23.4') throw new Error('Use Node.js 22.23.4');
if (process.env.FELAN_DEPENDENCY_INSTALLS !== 'deny' || !process.permission || process.permission.has('child')) {
  throw new Error('Run cases/record.sh to record offline');
}
const { data, pi } = await import('./latex-data.mjs');
const { Markdown } = await import(new URL('components/markdown.js', pi));
const { setCapabilities } = await import(new URL('terminal-image.js', pi));
const { renderLatex } = await import(new URL('latex.js', pi));
const { StreamingMarkdown } = await import(new URL('../../../original/apps/felan/dist/tui/streaming-markdown.js', import.meta.url));
const repo = fileURLToPath(new URL('../../..', import.meta.url));
const sgr = (open, close) => text => `\x1b[${open}m${text}\x1b[${close}m`;
const fg = n => sgr(`38;5;${n}`, 39);
const theme = Object.fromEntries(['heading', 'link', 'linkUrl', 'code', 'codeBlock', 'codeBlockBorder', 'quote', 'quoteBorder', 'hr', 'listBullet'].map((name, i) => [name, fg(20 + i)]));
Object.assign(theme, { bold: sgr(1, 22), italic: sgr(3, 23), strikethrough: sgr(9, 29), underline: sgr(4, 24) });
const styled = { color: fg(30), bgColor: sgr('48;5;31', 49), bold: true, italic: true, strikethrough: true, underline: true };
const highlight = (text, lang) => text.split('\n').map(line => fg(32)(`${lang ?? '?'}:${line}`));
const transform = (text, width) => text.replaceAll('{{width}}', String(width));
const widths = [20, 40, 80, 120];
const hand = {
  empty: '', whitespace: '  \t\r\n\n',
  headings: '# One **bold** `code` #\n## Two _em_\n### Three\n#### Four ###\n##### Five\n###### Six\n\nSetext *one*\n=============\n\nSetext **two**\n-------------\n\n#not-heading\nAnd trailing##',
  emphasis: '***both*** _em **bold**_ **bold *em*** a_b_c a*b*c __strong__ ***unbalanced** ****four**** foo***bar***baz\n\n* open* **open ** *a\\*b* ***a __b__ c*** \"*hello*\" **a\nsoft** __a_ b__ a***b**c* **`a*b`**',
  cjk: '你好**世界**结束。漢字*（注釈）*本文 日本語_強調_語。𠀀**（𠀁）**𠀂\n\nABC _かな_ 한글**중요**문장　中文~~删除~~段。!**符号**! \u3000\nhttps://example.test/路径，后文 <https://example.test/路径，> [中文](https://example.test/路径，)',
  unicode: 'a😀👩🏽‍🤝‍👩🏻🧑‍💻🇧🇬⚙️1️⃣ 👨‍👩‍👧‍👦 **🙂** _é_ a𠀀̈é ' + '甲乙丙丁'.repeat(16) + ' ' + 'LongIdentifier'.repeat(13),
  code: '`` `a` `` and ` a ` and `  ` and `a\nb`\n\n``` ts lint-info\nconst x = 1;\n\nconsole.log(x);\n```\n\n~~~text\\! extra\nhello\n~~~\n\n    indented\n    code\n\n  ```s\n    offset\n  ```\n\n````fence\n```\n````\n\n```\n```',
  links: '[inline](https://example.test "title") [angle](<https://a.test/p(1)> \'t\') [nested **name**](a(b)c) [empty]() <https://example.test> <me@example.test>\n\n[TEXT][r] [r][] [r] ![**alt** &amp;](photo.png) ![ref][i]\n\n[r]: /uri "ref"\n[i]: <a b> (title)\n\nwww.example.test https://example.test/(a). me@example.test ftp://a.test/x! [nested [link](/a)](/b)',
  missingLinks: '[never] ![no] [a][missing] [multi\nline]\n\n[A  B]: /r\n[A B] [a b][]\n\n[never](bad(unclosed) [label](<bad>) [edge](foo)tail) [\\[escaped\\]](/url)',
  quotes: '> Quote *em*\n> > More **bold**\n> > still\n>\n> - item\n>   - nested\n>\n>     quote code\n\n> lazy\ncontinued\n> back inside\n\n> > tight\n continuation\n> > resumed',
  lists: '3) First\n9) Second\n   continuation\n   - inner\n   - another\n\n     Paragraph.\n\n2) Third\n\n* A\n* B\n\n+ C\n+\n\n- [x] done\n- [X] uppercase\n- [ ] pending\n- [X] needs **format**\n\n- [x] loose\n\n- [ ] next\n\n- [x]\n\n-  five\n       indented',
  tables: '| Left heading | Center | Right |\n| :--- | :---: | ---: |\n| **bold** | `code` | first |\n| a verylongunbrokencellwordthatexceedsmostcolumnwidths | 👩🏻‍💻 *text* | a long value |\n| a\\|b | |\n| extra | x | y | z |\n\nA | B\n:-- | --:\nplain | www.example.test\n\n| Header | Only |\n| --- | --- |\n\nA | B | C | D | E | F\n--|--|--|--|--|--\nx|y|z|a|b|c',
  breaks: 'first  \nsecond\\\nthird\nsoft\n\n---\n\n***\n\n_ _ _\n\n~~gone~~ ~not~ ~~ spaced ~~ ~~a~ ~~b~~x ***~~c~~*** ~~escaped\\~mark~~\n\n	tab\r\nnew\rold',
  html: '<!-- opening -->\n\n# Visible\n\nword <!-- inline --> next <span title="x">**bold**</span> &amp; &copy; &#x1f600; &#65; &bogus;\n\n<div>\n  <i>still raw</i>\n  <!-- inside -->\n</div>\n\n<SCRIPT>\nraw\n</script>\n\n<!DOCTYPE html>\n\n<![CDATA[a]]>\n\n<?xml version="1.0"?>\n\n<!-- unclosed\nheading stays hidden',
  escapes: '\\*a\\* \\_ \\[ \\] \\# \\> \\~ \\| \\a \\\\ \\😀 \u00a0 nonbreaking\u00a0space\n\n`&amp;` [x](a\\*b) **escaped \\* marker**',
  math: '$x^2 + y_1$ and \\(\\frac{a}{b}\\) with $10 or $20 and $PATH$HOME; $x^2\n\n$$\n\\sum_{i=1}^{n} x_i=\\frac{1}{2}\n$$\n\n\\[\n\\begin{pmatrix}a & b\\\\c & d\\end{pmatrix}\n\\]\n\n$x \\undefined$ and \\(unclosed_{1',
  quoteBlocks: '> <div>\n> block <!-- hidden -->\n> </div>\n>\n> $$\n> \\frac{a}{b}\n> $$\n>\n> 3. [x] `done` and text\n> 4. [ ] next',
  mathTable: '$$ x ^ 2\n\n| Foo | Bar |\n| --- | --- |\n| $x_i$ | z |\n\n$$ y^2 $$',
  linkEdges: '._user@example.test +plus@example.test -dash@example.test plain@example.test user_name@host.test.\n\n[one](a(b(c)d)e) [two](a)b) [three](a((b) [four](<foo\\>>) [five](foo\n "title")\n\n[outer [inner](/inner)](/outer) [before ![image](/image) after](/outer) ![before [link](/link) after](/image)\n\n[one][two] [one][] [two] [THREE] [a\u00a0b]\n\n[one]: /one\n[two]: /two\n[three]: <>\n[a b]: /spaces\n[one]: /duplicate',
  listEdges: '0003) preserve\n9)\n\n-     indented code\n      same code\n\n- [x] # heading\n- [ ] > quote\n- [x] - nested\n\n1. one\n   2. nested\n      3. deep\n   resumed\n2. next\n\n> - list\n>   line\nmore\n> back\n\n>     code in quote\nnot continuation\n\n> Quote\n---\n\n> A\n> ---',
  punctuation: '*x*。_y_。**中文（テスト）**次。a\\。**b**あ **a[📌 label](/path)b** ~a~ ~~b~~ ***___x___***\n\n__foo__bar__baz__ ***foo**bar* *foo**bar*** _foo_bar_baz_ **foo*bar*baz** a **word**b\n\n [ *x* ](https://example.test/🤖) **[a][ref]**\n\n[ref]: /ref',
  htmlEdges: 'lead\n<span>inline tag</span>\n\n<PRe> x\n</pre> trailing\n\n<pre> *not parsed*\n\n</pre>\n\n<custom attr="x">\nline following\n\nText <a href="a">www.example.test</a> www.example.test\n\n<!--only-->\n\nParagraph. <!-- a --> <!-- b --> content\n\n<!--tail-->',
  fenceEdges: '  ```` rust\\+ fmt\n    a\n  b\n ```\n  ```` trailing\n \n  ````\n\n- ```\n  code\n  ``\n\n> ~~~\n> quote\n> ~~~\n\n        indented code\n\n        second block\n\n     \nend',
  tableEdges: 'No pipes\n:---:\nrow\n\n| | X |\n|---|---|\n| a\\\\|b | `c\\|d` |\n\n| a | b |\n|---|---|\n---\n\nHead|Math|Code\n--|--|--\nx|$a+b$|`x`\n\n\\[\na = b\n\n| A | B |\n| --- | --- |\n| x | y |',
  cjkAutolinks: 'https://a.test/漢字。 https://a.test/foo！ https://a.test/𠀁~~x~~ https://a.test/中文，尾。 \u0085 https://a.test/a\uFEFFz',
  rareWhitespace: '\uFEFFstart\u0085a\u2028 b\u2029 c\n\n ._edge@example.test\n\n??\n\n~~one\u2028two~~\n\n``a\u2028b``',
  transformed: '#### width {{width}}\n\n```rust extra\nlong highlighted code line with enough content to wrap\nsecond\n```\n\n[link](https://example.test)',
  terminalRows: '\x1b]1337;File=inline=1:SGVsbG8=\x07  \nnext',
  malformed: '## incomplete\n\n[broken](<href\n\n````rust\nopen\n```',
};
const streams = {
  prose: 'Title\n====\n\n*Hi* 😀 and **bold**\n\n1. one\n2. two\n\nLast\nline',
  fences: 'Before\n\n````js\nlet a = 1;\n````\n\n> Last\nline',
  math: 'Before\n\n$$\n\\frac{x}{y}\n$$\n\n$x^2$ next.\n',
  reference: '[name][r]\n\nnext\nline\n\n[r]: /path\n\nEnd\n',
  html: 'a\r\n\r\nb😀\nline\n\n<!-- comment -->\n\n<div>ok</div>\n',
  table: '| A | B |\n| --- | --- |\n| largeword | *é* |\n\nDone\n',
  reset: ['one\n\ntwo\nline\n\nthree\nline', 'replace\r\n\r\ntab\t and\nnext', '', 'end'],
};

const repeated = '**Bold** and `code`\n\n> _Quoted_ [link](/quote)\n\n';
const nested = '- **Outer**\n  - _Inner_\n\n    A | B\n    --|--\n    `x` | [y](/cell)\n\n';
const links = 'Visit www.example.test\n\n';
const raw = 'This is **raw**.\n\n';
const fence = '> ````rs\n> body\n> ```';
function growing(...deltas) {
  let source = '';
  return deltas.map(delta => (source += delta));
}
const math = (open, close) => growing(`Lead\n   \n${open}\nx^2\n${close}\n`, `\n  \n${open}\ny_1\n${close}\n`, '\nTail.');
const anchor = 'An <a href="/open">\n\n' + links + 'Tail';
const pre = 'An <pre>\n\n' + raw + 'Tail';
const updates = {
  repeated: [repeated + repeated + 'Tail', repeated + repeated + 'Tail grows', repeated + 'Tail grows again'],
  nested: growing(nested + 'Tail', '\nkeeps growing', '.'),
  lateReference: growing('[a][ref]\n\nNext\nline', '\n\n[ref]: /late', '\n\nEnd\n'),
  anchor: [links + 'Tail', ...growing(anchor, '\nClose </a>\n\n' + links + 'End\nline', '.')],
  pre: [raw + 'Tail', ...growing(pre, '\nClose </pre>\n\n' + raw + 'End\nline', '.')],
  partialFence: [...growing(fence, '\n\n# After\n', '\nEnd\nline', '.'), '# Before\n\n' + fence],
  mathDollars: math('$$', '$$'),
  mathBrackets: math('\\[', '\\]'),
};

function files(dir, suffix) {
  return readdirSync(dir, { withFileTypes: true }).sort((a, b) => a.name < b.name ? -1 : a.name > b.name ? 1 : 0).flatMap(entry => {
    const path = resolve(dir, entry.name);
    if (entry.isDirectory()) return files(path, suffix);
    return entry.isFile() && path.endsWith(suffix) ? [path] : [];
  });
}
function write(name, rows) {
  writeFileSync(new URL(name, import.meta.url), rows.map(row => JSON.stringify(row)).join('\n') + '\n');
}

const markdown = [];
function record(id, text, width, settings = {}, component) {
  const { paddingX = 0, paddingY = 0, defaultStyle = false, preserve = false, noLatex = false, hyperlinks = false, highlighted = false, transformed = false } = settings;
  setCapabilities({ images: null, trueColor: false, hyperlinks });
  const options = { preserveOrderedListMarkers: preserve, preserveBackslashEscapes: preserve, renderLatex: !noLatex, transform: transformed ? transform : undefined };
  if (component) component.setText(text);
  else component = new Markdown(text, paddingX, paddingY, highlighted ? { ...theme, highlightCode: highlight, codeBlockIndent: '> ' } : theme, defaultStyle ? styled : undefined, options);
  markdown.push({ id, text, width, ...settings, lines: component.render(width) });
}
for (const [id, text] of Object.entries(hand)) for (const width of widths) {
  for (const defaultStyle of [false, true]) for (const paddingX of [0, 2]) {
    record(id, text, width, { paddingX, paddingY: paddingX ? 1 : 0, defaultStyle });
  }
  if (['code', 'escapes', 'lists', 'links', 'math', 'quoteBlocks', 'transformed', 'linkEdges', 'listEdges'].includes(id)) {
    record(`${id}/options`, text, width, { paddingX: 1, defaultStyle: true, preserve: true, noLatex: true, hyperlinks: true, highlighted: true, transformed: true });
  }
}
for (const [doc, text] of Object.entries(streams)) for (const width of widths) {
  const stream = `${doc}/${width}`;
  const component = new StreamingMarkdown('', 1, theme);
  const cuts = [''];
  if (Array.isArray(text)) cuts.push(...text);
  else for (const scalar of text) cuts.push(cuts.at(-1) + scalar);
  for (const [i, prefix] of cuts.entries()) {
    record(`stream/${doc}/${i}`, prefix, width, { stream, paddingX: 1 }, component);
    record(`prefix/${doc}/${i}`, prefix, width, { paddingX: 2, defaultStyle: true });
  }
}
for (const [name, edits] of Object.entries(updates)) for (const width of widths) {
  for (const stream of [false, true]) {
    const group = `${name}/${width}`;
    const component = stream ? new StreamingMarkdown('', 1, theme) : new Markdown('', 1, 0, theme);
    for (const [index, source] of edits.entries()) {
      // A width change forces Pi to render the new tokens instead of returning cached lines.
      const stepWidth = name === 'anchor' || name === 'pre' ? width + index % 2 : width;
      const settings = { paddingX: 1, ...(stream ? { stream: group } : { direct: group }) };
      record(`updates/${stream ? 'stream' : 'direct'}/${name}/${index}`, source, stepWidth, settings, component);
    }
  }
}
const corpus = process.argv[2];
if (corpus) {
  for (const line of readFileSync(corpus, 'utf8').trimEnd().split('\n')) {
    const { id, text, width, paddingX, defaultStyle } = JSON.parse(line);
    if (id.startsWith('doc/') || id.startsWith('assistant/')) record(id, text, width, { paddingX, defaultStyle });
  }
} else {
  const docs = files(resolve(repo, 'docs'), '.md');
  for (const [i, path] of docs.entries()) {
    const source = readFileSync(path, 'utf8');
    const text = Array.from(source).slice(0, 900).join('');
    for (const width of widths) record(`doc/${relative(repo, path)}`, text, width, { paddingX: i % 2, defaultStyle: i % 2 !== 0 });
  }
  const transcripts = readdirSync(resolve(repo, 'migration/session-cases')).filter(name => name.startsWith('reference')).sort().flatMap(name => files(resolve(repo, 'migration/session-cases', name), '.jsonl').filter(path => path.includes('/transcripts/')));
  const messages = new Set();
  for (const path of transcripts) {
    const lines = readFileSync(path, 'utf8').trimEnd().split('\n');
    for (const line of lines) {
      if (!line) continue;
      const entry = JSON.parse(line);
      if (entry.type !== 'message' || entry.message?.role !== 'assistant' || !Array.isArray(entry.message.content)) continue;
      for (const part of entry.message.content) {
        if (part.type !== 'text' || !part.text || messages.has(part.text)) continue;
        messages.add(part.text);
        for (const width of widths) record(`assistant/${messages.size}`, part.text, width, { paddingX: 1, defaultStyle: true });
      }
    }
  }
  console.log(`Corpus: ${docs.length} docs and ${messages.size} distinct transcript messages`);
}
const latex = [];
function recordMath(id, source) {
  for (const display of [false, true]) latex.push({ id, source, display, result: renderLatex(source, { display }) ?? null });
}
const commands = new Set([...Object.keys(data.SYMBOLS), ...data.NAMED_OPERATORS, ...data.LIMIT_OPERATORS, ...data.DISPLAY_LIMIT_SYMBOLS,
  ...data.RELATION_COMMANDS, ...data.SPACING_COMMANDS, ...data.NEGATIVE_SPACING_COMMANDS, ...data.FONT_SWITCH_COMMANDS,
  ...data.IGNORED_COMMANDS, ...data.SIZE_COMMANDS, ...data.PLAIN_WRAPPERS, ...Object.keys(data.ACCENTS)]);
for (const c of commands) {
  const argument = data.PLAIN_WRAPPERS.has(c) || c in data.ACCENTS ? '{x}' : '';
  const context = data.LIMIT_OPERATORS.has(c) || data.DISPLAY_LIMIT_SYMBOLS.has(c) ? '_{i=0}^{n}' : '';
  recordMath(`command/${JSON.stringify(c)}`, `x\\${c}${argument}${context} y`);
}
for (const [id, source] of Object.entries({
  fractions: '\\frac{a+b}{\\dfrac{m}{n}}+\\tfrac{1}{2}', roots: '\\sqrt{x}+\\sqrt[3]{y}+\\sqrt[4]{z}+\\sqrt[5]{u+v}',
  misc: '\\boxed{x}+\\fbox{y}+\\binom{n}{2}+\\dbinom{n}{3}+\\tbinom{x}{y}+\\mathbb{CNQRZ}',
  operators: '\\operatorname{word}_k+\\operatorname*{cost}_{k=0}^N+\\sum\\nolimits_1^2+\\sin x\\cos(y)+\\log\\! w',
  relation: 'a\\not\\in S\\not= T\\not{xy}+\\left. \\middle| \\right)+a\\bmod b+a\\mod b\\pmod{p}\\pod{q}',
  scripts: 'x_{i+1}^{n}+x^{A+B}_z+y_{a_{b}}^{c^d}+\\overset{a}{b}+\\underset{c}{d}+\\stackrel{!}{=}',
  escaped: '\\{\\}\\$\\%\\#\\_\\&\\|\\\\ a\\\r\n b', malformed: '\\unknown{x}', missing: '\\frac{1}', bracket: '\\sqrt[1{x}',
  tooMany: '\\sum_{1}_{2}', unclosed: '{a', stray: 'a}', command: 'a\\', empty: '', unsupportedEnv: '\\begin{xyz}a\\end{xyz}',
  invalidEnvironment: '\\begin{matrix}a',
})) recordMath(id, source);
for (const env of ['equation', 'equation*', 'displaymath', 'aligned', 'align', 'align*', 'alignedat', 'alignat', 'alignat*', 'gather', 'gathered', 'multline', 'multline*', 'split', 'cases', 'cases*', 'array', 'matrix', 'smallmatrix', 'pmatrix', 'bmatrix', 'Bmatrix', 'vmatrix', 'Vmatrix']) {
  recordMath(`env/${env}`, `z=\\begin{${env}}${['array', 'alignedat', 'alignat', 'alignat*'].includes(env) ? '{2}' : ''}a&\\frac{1}{2}\\\\[5pt]c&\\text{when } d\\end{${env}}.`);
}
for (const [from] of Object.entries(data.NEGATED_SYMBOLS)) recordMath(`negated/${from}`, `\\not{${from}}`);
for (const [i, key] of Object.keys(data.SUPERSCRIPTS).entries()) recordMath(`sup/${i}`, `x^{${key}}`);
for (const [i, key] of Object.keys(data.SUBSCRIPTS).entries()) recordMath(`sub/${i}`, `x_{${key}}`);
for (const [index, { id, source, display }] of latex.entries()) {
  const markdownSource = display ? `$$\n${source}\n$$` : `inline \\(${source}\\) next`;
  record(`math-component/${id}/${display ? 'display' : 'inline'}`, markdownSource, widths[Math.floor(index / 2) % widths.length], { paddingX: 1, defaultStyle: true });
}
write('markdown.jsonl', markdown);
write('latex.jsonl', latex);

const lifecycle = [];
for (const stream of [false, true]) {
  let highlighted = 0;
  const counting = { ...theme, highlightCode: (code, lang) => {
    highlighted++;
    return highlight(code, lang);
  } };
  const initial = '```rs\ncode\n```\n\nNext\nline';
  const component = stream ? new StreamingMarkdown(initial, 0, counting) : new Markdown(initial, 0, 0, counting);
  const steps = [
    { width: 20 }, { width: 20 }, { width: 40 },
    { width: 40, text: `${initial} again` }, { width: 40, invalidate: true },
    { width: 40, text: '<!-- comment -->' }, { width: 40 },
  ];
  for (const [index, step] of steps.entries()) {
    if (step.text !== undefined) component.setText(step.text);
    if (step.invalidate) component.invalidate();
    lifecycle.push({ id: `${stream ? 'stream' : 'direct'}/${index}`, stream, initial, ...step, lines: component.render(step.width), highlighted });
  }
}
write('lifecycle.jsonl', lifecycle);
console.log(`${markdown.length} line cases; ${latex.length} math cases; ${lifecycle.length} lifecycle cases`);
