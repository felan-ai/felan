import {closeSync, openSync, writeSync} from 'node:fs';
import {caseFile, load, requireReferenceVersion} from './reference.mjs';

requireReferenceVersion();
const colors = await load('colors');
const fuzzy = await load('fuzzy');
const oklab = await load('oklab');
const terminal = await load('terminal-colors');
const out = openSync(caseFile('colors.jsonl'), 'w');
function record(module, fn, ...args) {
    let value;
    try { value = module[fn](...args) ?? null; }
    catch (error) { value = {error: error.message}; }
    writeSync(out, JSON.stringify([fn, args, value]) + '\n');
}

for (const n of [...Array.from({length: 256}, (_, n) => n), -1, 257, 12.5]) {
    record(colors, 'indexedColor', n);
    record(colors, 'parseColor', n);
}
for (const value of ['#AbC', '#abc123', '#abc\n', ' #abc', '256', '', 'oklch(90% .14 72deg)', 'OKLCH(\u00a0.8\u00a0.15\u00a0-70)', 'oklch(1 1e-1 +720)', 'oklch(0.7 0.1 1e3DEG)', 'oklch(0.4 0.5 0turn)', 'oklch(0 -1 40)', 'oklch(1e800 .2 0)', 'okhsl(-45deg 75% 30%)', 'OKHSL(300 1.0 .3)', 'okhsl(1 125% .3)', 'rgb(0 1 255)']) {
    record(colors, 'parseColor', value);
}
for (const [r, g, b] of [[255, 0, 0], [1, 12.25, 4], [2, -1, 4], [256, 2, 4], [1, 2, -0.5]]) {
    record(colors, 'rgbColor', r, g, b);
}
for (const [l, c, h] of [[1, .2, 400], [.75, .2, -30], [0, 0, 1], [1.01, .1, 0], [.4, -.1, 0]]) {
    record(colors, 'oklchColor', l, c, h);
}
for (const [h, s, l] of [[0, 1, .5], [360, 0, .8], [780, .8, .2], [-480, .1, .15], [2, 2, 0], [0, 0, -1]]) {
    record(colors, 'okhslColor', h, s, l);
}
const palette = Array.from({length: 256}, (_, n) => colors.indexedColor(n));
const conversions = [
    colors.parseColor('#000'), colors.parseColor('#fff'), colors.parseColor('#f00'), colors.parseColor('#0f0'), colors.parseColor('#00f'),
    colors.parseColor('#737373'), colors.parseColor('#abc123'), colors.parseColor('#ebbede'),
    colors.rgbColor(0.5, 1.5, 2.5), colors.rgbColor(128, 128, 127.5),
    colors.oklchColor(1, .3, 150), colors.oklchColor(0.4, .25, 280), colors.oklchColor(.95, 4.1, 310), colors.okhslColor(90, .95, .75),
];
for (const [i, color] of [...palette, ...conversions].entries()) {
    for (const fn of ['colorToRgb', 'colorToHex']) record(colors, fn, color);
    if (i % 23 === 0 || i >= 256) {
        for (const fn of ['colorToOkhsl', 'colorToOklch']) record(colors, fn, color);
        const rgb = colors.colorToRgb(color);
        record(oklab, 'rgbToOkhsl', rgb);
        record(oklab, 'rgbToOklab', rgb);
        record(oklab, 'oklabToLinearSrgb', oklab.rgbToOklab(rgb));
        record(oklab, 'linearSrgbToRgb', oklab.oklabToLinearSrgb(oklab.rgbToOklab(rgb)));
    }
    for (const mode of ['256color', 'truecolor']) {
        record(colors, 'backgroundAnsi', color, mode);
        record(colors, 'foregroundAnsi', color, mode);
    }
}
for (const n of [0, 1, .01, .15, .55, .8, .95, -.2, 1.2]) {
    record(oklab, 'oklabToOkhslLightness', n);
    for (const s of [0, 0.2, 0.8, 1]) record(oklab, 'okhslToRgb', n * 530, s, n);
}
for (const [i, color] of conversions.entries()) {
    const other = conversions[(i + 1) % conversions.length];
    for (const amount of [-.25, 0, .2, .5, 1, 1.01]) {
        record(colors, 'mixColors', color, other, amount, 'oklch');
        record(colors, 'mixColors', color, other, amount, 'srgb');
    }
    const attributes = Object.fromEntries(['bold', 'dim', 'italic', 'underline', 'inverse', 'strikethrough'].map((key, bit) => [key, i === 13 || (i & (1 << bit)) !== 0]));
    for (const t of ['彩色', '', '\x1b[0ma']) {
        record(colors, 'styleText', t, {fg: color, bg: other, ...attributes}, 'truecolor');
        record(colors, 'styleTextWithAnsi', t, i % 2 ? '\x1b[31m' : '', i % 3 ? '\x1b[42m' : '', attributes);
    }
}
for (const target of ['10', '11', '4;0', '4;221', '4;2000', '5']) {
    for (const value of ['#1234ff', '#11112222FFFF', '#bad', '#123456Z', 'RGB:aa/1234/0', 'rgBA:a/b/c/d', '0/f/f', '\u00a0rgb:1/2/3\t', 'rgb:X/f/1', '\x1b[4m']) {
        for (const term of ['\x07', '\x1b\\', '']) record(terminal, 'parseOscColorResponse', `\x1b]${target};${value}${term}`);
    }
}
for (const i of ['', '\x1b[?997;1n', '\x1b[?997;2n', '\x1b[?997;3n', '\x1b[?997;1n\x1b[?997;2n', '\x1b[?997;2n\x1b[?997;1n', '\x1b[?997;2nZ']) {
    record(terminal, 'parseTerminalColorSchemeReport', i);
}
const sample = ['', 'abc', 'openrouter openrouter/anthropic/claude-opus', 'Gpt-5.8', 'Gpt5', '5gpt', 'hello WORLD', 'a_b-c.d/e:F', '🛠️/テスト', 'Γεια ΚόΣΜΟΣ', '\ufeffİ/i', 'you/yue/山', 'abcabc', 'abac'] ;
const qs = ['', 'a', 'ABC', 'opus', '5gpt', 'gpt5', '-5gpt', '5gpt\n', 'gpt5b', 'ae', 'T', 'テ', '山', '🛠', '️', 'i', 'İ', 'Σ', 'os', 'κόσμος', ' 世界 ', 'b/c', 'open claude', ' / / '];
for (const q of qs) {
    for (const t of sample) record(fuzzy, 'fuzzyMatch', q, t);
    for (const items of [sample, [...sample].reverse(), [], ['gpt5', 'Gpt5', 'GPT5', '5gpt'], ['a', 'ab', 'ab', 'abc', 'ac', 'az']]) {
        const result = fuzzy.fuzzyFilter(items, q, (item) => item);
        writeSync(out, JSON.stringify(['fuzzyFilter', [items, q], result]) + '\n');
    }
}
const ranked = [
    ['best', 'alma/beta', 40.5],
    ['partial', 'alma', 0],
    ['near', 'alma z beta', 0],
    ['tie-first', 'alma beta', 0.5],
    ['tie-second', 'alma beta', 0.5],
    ['last', 'alma betaz', 0],
    ['unmatched', 'gamma', -1000],
];
for (const [items, query, weighted] of [
    [ranked, 'alma/beta', true],
    [ranked, 'alma/beta', false],
    [[...ranked].reverse(), 'alma beta', true],
    [ranked, '', true],
    [ranked, ' / / ', true],
    [ranked, 'unmatched token', true],
]) {
    const calls = [];
    const result = fuzzy.fuzzyFilter(items, query, (item) => item[1], weighted ? (item) => {
        calls.push(item[0]);
        return item[2];
    } : undefined);
    writeSync(out, JSON.stringify(['fuzzyRank', [items, query, weighted], {items: result.map((item) => item[0]), calls}]) + '\n');
}
closeSync(out);
