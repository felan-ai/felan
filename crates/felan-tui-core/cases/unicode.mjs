import {readFileSync, writeFileSync} from 'node:fs';
import {caseFile, load, pi, requireReferenceVersion} from './reference.mjs';

requireReferenceVersion();
const utils = await load('utils');
const {eastAsianWidth} = await import(new URL('../../../get-east-asian-width/index.js', pi));
const word = utils.getWordSegmenter();
const rgi = /^\p{RGI_Emoji}$/v;
const tests = [
    ['ZERO', /^\p{Default_Ignorable_Code_Point}|\p{Control}|\p{Mark}|\p{Surrogate}$/v],
    ['NON_PRINTING', /^[\p{Default_Ignorable_Code_Point}\p{Control}\p{Format}\p{Mark}\p{Surrogate}]$/v],
    ['MARK', /^\p{Mark}$/v],
    ['SPACING', /^(?:[\p{Spacing_Mark}--[\u1734\u302E\u302F]]|[\u065F\u0F7F\u102B\u102C\u1031\u1033-\u1035\u1038\u103A-\u103E])$/v],
    ['CJK', utils.cjkBreakRegex],
    ['CJK_PUNCTUATION', utils.cjkPunctuationRegex],
    ['WIDE', (cp) => eastAsianWidth(cp) === 2],
    ['SINGLE_EMOJI', rgi],
    ['WORD_LIKE', (cp) => word.segment(String.fromCodePoint(cp)).containing(0).isWordLike],
];

function ranges(getValue, include = () => true) {
    const result = [];
    for (let cp = 0; cp <= 0x10ffff; cp++) {
        if (cp >= 0xd800 && cp <= 0xdfff) continue;
        const value = getValue(cp);
        if (!include(value)) continue;
        const last = result.at(-1);
        if (last && last[1] + 1 === cp && last[2] === value) last[1] = cp;
        else result.push([cp, cp, value]);
    }
    return result;
}

const hex = (cp) => `0x${cp.toString(16)}`;
let source = '';
for (const [name, test] of tests) {
    source += `pub(super) const ${name}: &[(u32, u32)] = &[\n`;
    const fn = typeof test === 'function' ? test : (cp) => test.test(String.fromCodePoint(cp));
    for (const [first, last] of ranges(fn, Boolean)) source += `    (${hex(first)}, ${hex(last)}),\n`;
    source += '];\n';
}

const emojiTest = process.argv[2];
if (!emojiTest) throw new Error('Pass the Unicode 17.0 emoji-test.txt path.');
const emoji = new Set();
for (const line of readFileSync(emojiTest, 'utf8').split('\n')) {
    const match = /^([0-9A-F ]+) +;/.exec(line);
    if (!match) continue;
    const cps = match[1].trim().split(/ +/).map((hex) => Number.parseInt(hex, 16));
    const value = String.fromCodePoint(...cps);
    if (cps.length > 1 && rgi.test(value)) emoji.add(value);
}
if (emoji.size < 2500) throw new Error('Incomplete Unicode emoji candidates.');
source += 'pub(super) const EMOJI: &[&str] = &[\n';
for (const value of [...emoji].sort((a, b) => Buffer.compare(Buffer.from(a), Buffer.from(b)))) {
    const escaped = [...value].map((c) => `\\u{${c.codePointAt(0).toString(16)}}`).join('');
    source += `    "${escaped}",\n`;
}
source += '];\n';
writeFileSync(new URL('../src/unicode_data.rs', import.meta.url), source);
writeFileSync(caseFile('width-ranges.jsonl'), ranges((cp) => utils.visibleWidth(String.fromCodePoint(cp))).map((r) => JSON.stringify(r)).join('\n') + '\n');
writeFileSync(caseFile('emoji.jsonl'), [...emoji].map((s) => JSON.stringify([s, utils.visibleWidth(s)])).join('\n') + '\n');
