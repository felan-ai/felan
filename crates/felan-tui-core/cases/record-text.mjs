import {closeSync, openSync, writeFileSync, writeSync} from 'node:fs';
import {caseFile, load, requireReferenceVersion} from './reference.mjs';

requireReferenceVersion();
const u = await load('utils');
const w = await load('word-navigation');
const tui = await load('tui');
const out = openSync(caseFile('text.jsonl'), 'w');

let seed = 0x9a8b7c6d;
function random(max) {
    seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
    return Math.floor((seed / 0x100000000) * max);
}
const pick = (items) => items[random(items.length)];
const bg = (s) => `\x1b[48;2;1;2;3m${s}\x1b[49m`;
const atomic = (s) => s.startsWith('[');
const custom = (s) => [...s.matchAll(/\[paste:[^\]]+\]|\s+|[^\s]/gu)].map((m) => ({segment: m[0], isWordLike: !u.isWhitespaceChar(m[0])}));
const boundaryAtEnd = new RegExp(`${u.autocompleteBoundaryRegex.source}$`, 'u');
const word = u.getWordSegmenter();
const grapheme = u.getGraphemeSegmenter();
const units = (s) => s.split('').map((code) => code.charCodeAt(0));
const write = (value) => writeSync(out, JSON.stringify(value, (_, item) =>
    typeof item === 'string' && !item.isWellFormed() ? {utf16: units(item)} : item) + '\n');
const runs = [
    '', 'x', ' ', '  ', 'a b', 'éÀō', 'foo.bar', '/bin/sh', 'ab\tcd', '\t', '\r\n', '\n', '\r', '\u0085\0\x7f',
    'hello', '한글', '한', 'こんにちは', '世界', '，文。', '🍕', '👍🏽', '👩‍💻', '❤️‍🔥', '🇧🇬', '🇦', '🇦🇧🇨', '🏳️‍🌈',
    '1️⃣', '#⃣', '👩‍👩‍👧‍👦', '\u0301\u0300', 'á', 'x\u200d', '\u200b\u2060\ufeff', 'क्‍ष', 'का', 'ำ', 'ນ້ຳ',
    'กําลัง', 'க்', 'ｶﾞ', '᠎', '\u0f7f', '\u065f', '\u102b', '᩠ᩣ', '𒀀', '𰀀', '𓀀', '\u{1cc00}', '\u2028', '\u3000',
    '\x1b[2J\x1b[H', '\x1b[10G', '\x1b[1;2;4;9m', '\x1b[21;22;24;29m', '\x1b[38;5;249m', '\x1b[48;5;10m',
    '\x1b[38;2;1;2;3;31m', '\x1b[48;2;255;0;8m', '\x1b[048;2;1;;3m', '\x1b[0m', '\x1b[m', '\x1b[39;49m',
    '\x1b]8;id=a;https://example.test/界\x1b\\', '\x1b]8;;https://a.test/\x07', '\x1b]8;;\x1b\\', '\x1b]8;;\x07',
    '\x1b]0;title\t\x07', tui.CURSOR_MARKER, tui.renderFakeCursor('界'), '\x1b_Gf=100;i=1;\x1b\\',
    '\x1bPqdata\x1b\\', '\x1b[?25l', '\x1b[', '\x1b]8;;open', '\x1b_', '\x1b', '\x1b]8;;a\x1bZ\x07',
];
const fixed = [
    'ASCII only', 'a'.repeat(8192), '漢字'.repeat(256), '👩‍💻'.repeat(93), ' '.repeat(400),
    '\x1b[48;2;1;2;3m a \x1b[0m\n\x1b[4m x', '\x1b[4m漢英\x1b[24m ',
    '\x1b]8;id=ab;abc\x07' + 'word '.repeat(120), '刣პერი', 'អក្សរខ្មែរ', 'ภาษาไทย',
    'สวัสดีครับผมมาจากกรุงเทพฯ', '今天的天气很好', '東京都に行きました', 'アップルパイとカタカナ',
    'ខ្ញុំចូលចិត្តអានសៀវភៅ', 'မြန်မာစာစမ်းသပ်မှု', 'ພາສາລາວ', "I can't take 1,000.50 / ABC.example",
    ' [paste:42] /x42', 'ก่อนหลัง Noë̈l A　B', 'אחד שתיים １，二', 'ＣＡＴ　カタカナ',
    // These are lone UTF-16 code units, not scalars.
    '\ud800', '\udfff', 'before\ud800after', '\ud83d\udc69\ud800\x1b[31m',
];
const complete = [...fixed, ...runs];
const generated = [...complete];
for (let i = 0; i < 20100; i++) {
    let input = '';
    const count = 1 + random(5);
    for (let j = 0; j < count; j++) input += pick(runs);
    if (i % 37 === 0) {
        let cp = random(0x110000);
        if (cp >= 0xd800 && cp <= 0xdfff) cp += 0x800;
        input += String.fromCodePoint(cp);
    }
    generated.push(input);
}

for (const [index, t] of generated.entries()) {
    const width = index % 4 === 0 ? index % 201 : random(23);
    const pos = random(26);
    const strict = random(2) === 0;
    const ellipsis = pick(['...', '', '…', '🍕', '\x1b[31m…\x1b[0m', '\t', 'a\u0301b', '\x1b]8;;https://a.test/\x07··']);
    const pad = random(2) === 0;
    const before = random(17);
    const cursor = random(t.length + 2);
    const ansiPos = t.indexOf('\x1b');
    const opts = index % 11 === 0 ? {segment: custom, isAtomicSegment: atomic} : undefined;
    const options = !!opts;
    const result = {
        visibleWidth: u.visibleWidth(t),
        stripTerminalSequences: u.stripTerminalSequences(t),
        replaceControlCharacters: u.replaceControlCharacters(t),
        getGraphemeCellRange: u.getGraphemeCellRange(t, pos) ?? null,
        getOsc8LinkAtColumn: u.getOsc8LinkAtColumn(t, pos) ?? null,
        normalizeTerminalOutput: u.normalizeTerminalOutput(t),
        extractAnsiCode: u.extractAnsiCode(t, ansiPos),
        getActiveBackgroundAnsi: u.getActiveBackgroundAnsi(t),
        flattenLines: u.flattenLines([t]) ?? null,
        wrapTextWithAnsi: u.wrapTextWithAnsi(t, width),
        isWhitespaceChar: u.isWhitespaceChar(t),
        isPunctuationChar: u.isPunctuationChar(t),
        applyBackgroundToLine: u.applyBackgroundToLine(t, width, bg),
        truncateToWidth: u.truncateToWidth(t, width, ellipsis, pad),
        sliceByColumn: u.sliceByColumn(t, pos, width, strict),
        sliceWithWidth: u.sliceWithWidth(t, pos, width, strict),
        extractSegments: u.extractSegments(t, before, pos, width, strict),
        cjkBreakRegex: u.cjkBreakRegex.test(t),
        cjkPunctuationRegex: u.cjkPunctuationRegex.test(t),
        autocompleteSeparatorRegex: u.autocompleteSeparatorRegex.test(t),
        autocompleteBoundaryRegex: boundaryAtEnd.test(t),
        getGraphemeSegmenter: [...grapheme.segment(t)].map((v) => [v.index, v.segment]),
        findWordBackward: w.findWordBackward(t, cursor, opts),
        findWordForward: w.findWordForward(t, cursor, opts),
    };
    if (!t.isWellFormed()) {
        write([index, {skip: 'lone surrogate', utf16: units(t)}, result]);
    } else {
        write([index, [t, width, pos, strict, ellipsis, pad, before, cursor, ansiPos, options], result]);
    }
}

for (const [index, t] of complete.filter((s) => s.isWellFormed()).entries()) {
    write([`segments-${index}`, t, [...word.segment(t)].map((v) => [v.index, v.segment, v.isWordLike])]);
}
closeSync(out);

const osc8 = (url, s, end = '\x1b\\') => `\x1b]8;id=fixture;${url}${end}${s}\x1b]8;;${end}`;
const link = 'https://example.test/界';
const layout = [
    ['box-frame', '\x1b[34m┌──────┐\x1b[0m\n\x1b[34m│\x1b[0m ░▒▓█ \x1b[34m│\x1b[0m\n└──────┘'],
    ['box-tab-link', `┌─\t${osc8(link, '\x1b[7m▀▄▌▐\x1b[27m')}─┐`],
    ['block-edges', osc8(link, '\x1b[36m\u2500\u259f\x1b[0m\tASCII\u24ff\u25a0', '\x07')],
    ['greek-cyrillic-cjk', `AΩЖ界πσЯ猫Z`],
    ['cyrillic-marks', `AΩЖ${Array.from({length: 7}, (_, i) => String.fromCharCode(0x483 + i)).join('')}πЖ界Z`],
    ['mixed-link', `┤${osc8(link, 'ΩЖ\u0483\u0488界✈️👩‍💻Я\t█', '\x07')}├`],
    ['mixed-plain', '©︎ΩЖ\u0484界\u{e0100}🌈👩‍💻Я\t█'],
    ['ansi-between-base-and-mark', `Ω\x1b[31mЖ\x1b[0m\u0486${osc8(link, '✈️👩‍💻界')}▟`],
];
const layoutRows = layout.map(([id, input]) => {
    const widths = [1, 2, 4, u.visibleWidth(input)];
    const cuts = Array.from({length: u.visibleWidth(input) + 2}, (_, column) => {
        const strict = column % 2 === 0;
        return [column, strict, {
            cell: u.getGraphemeCellRange(input, column) ?? null,
            link: u.getOsc8LinkAtColumn(input, column) ?? null,
            slice: u.sliceWithWidth(input, column, 2, strict),
            segments: u.extractSegments(input, column, column + 1, 3, strict),
            truncate: u.truncateToWidth(input, column, '\x1b[2m…\x1b[0m', strict),
        }];
    });
    return [id, input, u.visibleWidth(input), widths.map((width) => [width, u.wrapTextWithAnsi(input, width)]), cuts];
});
writeFileSync(caseFile('layout.jsonl'), layoutRows.map((row) => JSON.stringify(row)).join('\n') + '\n');

const sweep = [];
for (const [prefix, suffix] of [['AΩ', 'Яz'], ['AΩ\u0600', '\u0301Я界'], ['👩‍💻', '\ufe0f界']]) {
    for (const [first, last] of [
        [0x20, 0x7e], [0xa0, 0x2ff], [0x370, 0x52f], [0x2010, 0x2bff],
        [0x3040, 0x3096], [0x30a0, 0x30ff], [0x4e00, 0x9fff], [0xff01, 0xff60],
    ]) {
        let lastRow;
        for (let cp = first; cp <= last; cp++) {
            const input = prefix + String.fromCodePoint(cp) + suffix;
            const width = u.visibleWidth(input);
            const cell = u.getGraphemeCellRange(input, 2) ?? null;
            const expected = JSON.stringify([width, cell]);
            if (lastRow?.expected === expected) {
                lastRow.row[3] = cp;
            } else {
                const row = [prefix, suffix, cp, cp, width, cell];
                sweep.push(row);
                lastRow = {row, expected};
            }
        }
    }
}
writeFileSync(caseFile('grapheme-ranges.jsonl'), sweep.map((row) => JSON.stringify(row)).join('\n') + '\n');
