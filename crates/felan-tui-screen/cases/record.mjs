import { writeFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { recordAlternate } from './record-alternate.mjs';

if (process.versions.node !== '22.23.4') throw new Error('Use Node.js 22.23.4');

const dist = new URL('../../../original/node_modules/.pnpm/@earendil-works+pi-tui@1.10.0/node_modules/@earendil-works/pi-tui/dist/', import.meta.url);
const { TuiMainScreen } = await import(new URL('tui-main-screen.js', dist));
const { CURSOR_MARKER, renderFakeCursor } = await import(new URL('tui.js', dist));
const { registerKittyImageMetadata, setCapabilities } = await import(new URL('terminal-image.js', dist));
const { formatProgramStatus, isProgramStatusReply } = await import(new URL('program-status.js', dist));
const { formatProgramResume, formatProgramResumeClear } = await import(new URL('program-resume.js', dist));
const { parseKeyboardProtocolNegotiationSequence } = await import(new URL('terminal.js', dist));

const m = CURSOR_MARKER;
const fake = renderFakeCursor('X');
const image = (id, rows = 2) => `\x1b_Ga=T,i=${id},c=4,r=${rows};AAAA\x1b\\`;
const kitty = image(7);
const history = Array.from({length: 40}, (_, i) => `row-${i}`);
const cursorHistory = [...history.slice(0, -6), `\x1b]133;A\x07\x1b]133;B\x1b\\a\t${m}${fake}`, ...history.slice(-5)];
const imageHistory = [...history.slice(0, -5), image(23, 3), '', '', ...history.slice(-3)];
const sparseImages = [image(31), '', ...history.slice(0, 30), image(17), '', image(9), '', 'tail'];
const styledRows = ['\x1b[31mred', '\x1b]8;;https://example.invalid\x07link', '', image(7, 1), 'tail'];
const release = '\x1b[97;1:3u';
const press = '\x1b[97;1u';
const escMouse = '\x1b[<0;3;2M';

const cases = [
    ['children-and-diff', {}, [
        ['start'], ['add', 'a', ['hello', 'world']], ['add', 'b', ['tail']], ['flush'],
        ['set', 'a', ['HELLO', 'world']], ['request'], ['request'], ['flush'],
        ['set', 'a', ['HELLO', 'earth']], ['now'], ['request'], ['flush'],
        ['remove', 'a'], ['request'], ['flush'], ['clear'], ['request'], ['flush'],
        ['add', 'c', ['new']], ['force'], ['flush'], ['set', 'c', ['latest']], ['now', true],
        ['inspect'], ['stop'], ['request'], ['flush'], ['now'],
    ]],
    ['append-scroll-and-shrink', {rows: 4}, [
        ['start'], ['add', 'a', ['1', '2']], ['flush'],
        ['set', 'a', ['1', '2', '3', '4', '5', '6', '7', '8']], ['request'], ['flush'],
        ['set', 'a', ['1', '2', '3', '4', '5', '6', 'SEVEN', '8']], ['request'], ['flush'],
        ['set', 'a', ['1', '2', '3', '4', '5', '6', 'SEVEN']], ['request'], ['flush'],
        ['set', 'a', ['one', '2', '3', '4', '5']], ['request'], ['flush'],
        ['set', 'a', ['one', '2']], ['request'], ['flush'], ['clearOnShrink', true],
        ['set', 'a', ['one']], ['request'], ['flush'], ['inspect'], ['stop'],
    ]],
    ...[false, true].map((termux) => [`resize${termux ? '-termux' : ''}`, {rows: 4, termux}, [
        ['start'], ['add', 'a', ['one', 'two', 'three', 'four', 'five', 'six', 'seven']], ['flush'],
        ['resize', 20, 7], ['flush'], ['resize', 12, 3], ['flush'],
        ['resize', 12, 7], ['flush'], ['resize', 12, 2], ['flush'],
        ['set', 'a', ['one', 'two', 'three', 'four', 'five', 'Six', 'seven', 'eight']], ['request'], ['flush'],
        ['inspect'], ['stop', true],
    ]]),
    ['cursor-and-ansi', {rows: 4, showHardware: true}, [
        ['start'], ['add', 'a', [`hidden${m}`, 'one', `${m}two`, `瑪${m}${fake}`, 'tail']], ['flush'],
        ['set', 'a', [`hidden${m}`, 'one', `tw${m}o`, `瑪${fake}`, `${m}tail${m}`]], ['request'], ['flush'],
        ['showHardware', false], ['flush'], ['showHardware', true], ['flush'],
        ['set', 'a', ['\x1b]133;A\x07\x1b]133;B\x1b\\one', 'a\tX', `💡\x1b[31m${m}${fake}`, 'tail']], ['request'], ['flush'],
        ['resize', 18, 8], ['flush'], ['inspect'], ['stop'],
    ]],
    ...['top-left', 'top-center', 'top-right', 'left-center', 'center', 'right-center', 'bottom-left', 'bottom-center', 'bottom-right'].map((anchor) => [`overlay-${anchor}`, {columns: 16, rows: 5}, [
        ['start'], ['add', 'a', ['abcdefghijklmnop', '\x1b[31m0123456789ABCDEF\x1b[0m', 'xxx']], ['focus', 'a'], ['flush'],
        ['overlay', 'b', ['élong long line', `💡${m}${fake}`], {anchor, width: 5}], ['flush'], ['inspect', 'b'],
        ['input', 'x'], ['flush'], ['hidden', 'b', true], ['flush'], ['inspect', 'b'],
        ['hidden', 'b', false], ['flush'], ['inspect', 'b'], ['hide', 'b'], ['flush'], ['inspect'], ['stop'],
    ]]),
    ['overlay-sizing-and-stack', {columns: 20, rows: 8}, [
        ['start'], ['add', 'a', ['one', 'two']], ['focus', 'a'], ['flush'],
        ['overlay', 'b', ['one', 'two', 'three', 'four'], {width: '12.5%', minWidth: 6, maxHeight: '37.5%', row: '100%', col: '50%', margin: {top: 1, left: 3, right: 2, bottom: 1}, offsetX: 2, offsetY: -1}], ['flush'], ['inspect', 'b'],
        ['overlay', 'c', ['A', 'B', 'C'], {width: 50, maxHeight: 2, row: 1, col: 0, margin: 2, nonCapturing: true}], ['flush'], ['inspect', 'c'],
        ['bring', 'b'], ['flush'], ['bring', 'c'], ['flush'], ['inspect', 'c'],
        ['unfocus', 'c'], ['flush'], ['inspect', 'c'], ['hideTop'], ['flush'], ['inspect', 'b'],
        ['hide', 'b'], ['flush'], ['overlay', 'd', ['note'], {row: 'bogus', col: 'bogus', width: 'bogus', visibleAt: 20}], ['flush'], ['inspect', 'd'],
        ['resize', 16, 5], ['flush'], ['input', 'r'], ['flush'], ['inspect', 'd'],
        ['resize', 20, 5], ['flush'], ['input', 's'], ['flush'], ['inspect', 'd'], ['stop', true],
    ]],
    ['overlay-focus-restoration', {}, [
        ['start'], ['add', 'a', ['editor']], ['add', 'p', ['prompt']], ['focus', 'a'], ['flush'],
        ['overlay', 'b', ['menu'], {width: 5}], ['flush'], ['overlay', 'c', ['picker'], {width: 6}], ['flush'],
        ['hide', 'b'], ['flush'], ['hide', 'c'], ['flush'], ['inspect'],
        ['overlay', 'd', ['other'], {width: 5}], ['flush'], ['focus', 'p'], ['input', '1'], ['flush'],
        ['unfocus', 'd', 'a'], ['remove', 'p'], ['focus', null], ['flush'], ['input', '2'], ['flush'],
        ['focus', 'd'], ['focus', 'a'], ['input', '3'], ['flush'], ['inspect', 'd'], ['stop'],
    ]],
    ['keyboard-and-mouse', {columns: 15, rows: 5}, [
        ['start'], ['add', 'a', ['editor', 'other'], false, 'focus'], ['focus', 'a'], ['flush'],
        ['input', release], ['flush'], ['input', press], ['flush'], ['input', escMouse], ['flush'],
        ['input', '\x1b[200~contains:3u\x1b[201~'], ['flush'],
        ['mouse', 'base', 'press', 2, 1], ['mouse', 'overlay', 'press', 2, 1],
        ['overlay', 'b', ['menu'], {anchor: 'top-left', width: 5}, true, 'focus'], ['flush'],
        ['input', release], ['flush'], ['mouse', 'overlay', 'press', 1, 0], ['mouse', 'overlay', 'wheel', 1, 0],
        ['overlay', 'c', ['notice'], {anchor: 'top-left', width: 5, nonCapturing: true}], ['flush'],
        ['mouse', 'overlay', 'press', 1, 0], ['hideTop'], ['flush'], ['mouse', 'overlay', 'press', 1, 0], ['stop'],
    ]],
    ['kitty-rows-and-overlay', {columns: 14, rows: 5, images: true}, [
        ['start'], ['add', 'a', ['head', kitty, '', 'tail']], ['flush'],
        ['input', '\x1b[6;16;8t'], ['flush'], ['set', 'a', ['HEAD', kitty, '', 'tail']], ['request'], ['flush'],
        ['overlay', 'b', ['fit'], {row: 2, col: 0, width: 3}], ['flush'], ['inspect', 'b'], ['hide', 'b'], ['flush'],
        ['set', 'a', ['HEAD', 'tail']], ['request'], ['flush'], ['force'], ['flush'], ['stop'],
    ]],
    ['equal-scrollback-and-tail-edit', {rows: 5}, [
        ['start'], ['add', 'a', history], ['flush'],
        ['set', 'a', [...history]], ['request'], ['flush'], ['request'], ['flush'],
        ['set', 'a', [...history.slice(0, -1), 'edited-tail']], ['request'], ['flush'],
        ['request'], ['flush'], ['inspect'], ['stop'],
    ]],
    ['viewport-boundary-cursor', {rows: 5, columns: 24, termux: true, showHardware: true}, [
        ['start'], ['add', 'a', cursorHistory], ['focus', 'a'], ['flush'],
        ['resize', 24, 6], ['flush'], ['request'], ['flush'],
        ['resize', 24, 5], ['flush'], ['showHardware', false], ['flush'], ['request'], ['flush'],
        ['resize', 24, 6], ['flush'], ['showHardware', true], ['flush'], ['inspect'], ['stop'],
    ]],
    ['overlay-crosses-scrollback-image', {columns: 16, rows: 5, images: true}, [
        ['registerImage', 23, 3], ['start'], ['add', 'a', imageHistory], ['flush'], ['request'], ['flush'],
        ['overlay', 'b', ['cover'], {row: 0, col: 0, width: 5}], ['flush'], ['request'], ['flush'],
        ['hide', 'b'], ['overlay', 'b', ['cover'], {row: 0, col: 6, width: 5}], ['flush'],
        ['hide', 'b'], ['flush'], ['inspect'], ['stop'],
    ]],
    ['sparse-kitty-rows-in-scrollback', {rows: 8, images: true}, [
        ['start'], ['add', 'a', sparseImages], ['flush'], ['request'], ['flush'],
        ['set', 'a', [...sparseImages.slice(0, -1), 'TAIL']], ['request'], ['flush'],
        ['set', 'a', [...sparseImages.slice(0, -4), 'reserved', image(5), '', 'TAIL']], ['request'], ['flush'],
        ['set', 'a', [...sparseImages.slice(0, -3), 'TAIL']], ['request'], ['flush'], ['inspect'], ['stop'],
    ]],
    ['resets-on-text-writes', {images: true}, [
        ['start'], ['add', 'a', styledRows], ['flush'], ['capture'],
        ['set', 'a', ['\x1b[1mbold', ...styledRows.slice(1, -1), 'TAIL']], ['request'], ['flush'], ['capture'], ['stop'],
    ]],
    ...[false, true].map((clearOnShrink) => [`trailing-blank-rows${clearOnShrink ? '-clear-on-shrink' : ''}`, {rows: 4}, [
        ['start'], ['clearOnShrink', clearOnShrink], ['add', 'a', ['head', 'tail']], ['flush'],
        ['set', 'a', ['head', 'tail', '', '']], ['request'], ['flush'],
        ['set', 'a', ['head', 'tail', '']], ['request'], ['flush'],
        ['set', 'a', ['head', 'tail']], ['request'], ['flush'], ['inspect'], ['stop'],
    ]]),
    ...[['same-image', [image(7, 1)]], ['blank', ['']], ['removed', []]].map(([suffix, restored]) => [`restore-kitty-${suffix}`, {images: true}, [
        ['start'], ['add', 'a', ['unchanged', image(7, 1)]], ['flush'], ['capture'],
        ['stop', true], ['start'], ['restore'], ['set', 'a', ['unchanged', ...restored]], ['flush'],
        ['capture'], ['request'], ['flush'], ['inspect'], ['stop'],
    ]]),
    ['listeners', {}, [
        ['start'], ['add', 'a', ['edit']], ['focus', 'a'], ['flush'],
        ['listeners'], ['input', 'rewrite'], ['flush'], ['input', 'skip'], ['flush'],
        ['notifyColors', true], ['input', '\x1b[?997;2n'], ['input', '\x1b[?997;1n'], ['flush'],
        ['input', '\x1b[68;6u'], ['flush'], ['stop'],
    ]],
];

function record([name, options, steps]) {
    const writes = [], events = [];
    const terminal = {
        columns: options.columns ?? 16, rows: options.rows ?? 6,
        start(input, resize) { this.input = input; this.resize = resize; events.push(['start']); },
        stop() { events.push(['stop']); },
        write(value) { writes.push(value); },
        hideCursor() { this.write('\x1b[?25l'); },
        showCursor() { this.write('\x1b[?25h'); },
    };
    const tui = new TuiMainScreen(terminal, options.showHardware);
    const components = new Map(), handles = new Map();
    let captured;
    const component = (id, lines, releases = false, mouse) => {
        const value = {
            id, lines, focused: false, wantsKeyRelease: releases,
            render() { return this.lines; },
            invalidate() { events.push(['invalidate', id]); },
            handleInput(data) { events.push(['input', id, data]); },
        };
        if (mouse) value.handleMouse = (event) => {
            events.push(['mouse', id, event.type, event.x, event.y, event.width, event.height]);
            return { focus: true, capture: true };
        };
        components.set(id, value);
        return value;
    };
    const ticks = [], timers = new Map();
    const original = [process.nextTick, globalThis.setTimeout, globalThis.clearTimeout];
    const drain = () => {
        for (let count = 0; ticks.length || timers.size; count++) {
            if (count > 100) throw Error(`Unsettled scheduler in ${name}`);
            if (ticks.length) ticks.shift()();
            else {
                const [id, fn] = timers.entries().next().value;
                timers.delete(id);
                fn();
            }
        }
    };
    process.nextTick = (fn, ...args) => { ticks.push(() => fn(...args)); };
    globalThis.setTimeout = (fn, _delay, ...args) => { const id = {}; timers.set(id, () => fn(...args)); return id; };
    globalThis.clearTimeout = (id) => timers.delete(id);
    if (options.termux) process.env.TERMUX_VERSION = '1';
    else delete process.env.TERMUX_VERSION;
    setCapabilities({images: options.images ? 'kitty' : null, hyperlinks: false, trueColor: false});
    try {
        const expected = steps.map(([op, a, b, c, d, e]) => {
            switch (op) {
                case 'start': tui.start(); break;
                case 'stop': tui.stop({preserveScreen: a}); break;
                case 'capture':
                    captured = tui.captureRenderState();
                    events.push(['capture', captured.previousLines]);
                    break;
                case 'restore': tui.restoreRenderState(captured); break;
                case 'registerImage': registerKittyImageMetadata({imageId: a, columns: 4, rows: b, widthPx: 32, heightPx: 16 * b}); break;
                case 'add': tui.addChild(component(a, b, c, d)); break;
                case 'set': components.get(a).lines = b; break;
                case 'remove': tui.removeChild(components.get(a)); break;
                case 'clear': tui.clear(); break;
                case 'request': tui.requestRender(); break;
                case 'force': tui.requestRender(true); break;
                case 'now': tui.renderNow(a); break;
                case 'flush': drain(); break;
                case 'focus': tui.setFocus(components.get(a) ?? null); break;
                case 'overlay': {
                    const {visibleAt, ...options} = c;
                    if (visibleAt) options.visible = (width) => width >= visibleAt;
                    handles.set(a, tui.showOverlay(component(a, b, d, e), options));
                    break;
                }
                case 'hide': handles.get(a).hide(); break;
                case 'hideTop': tui.hideOverlay(); break;
                case 'hidden': handles.get(a).setHidden(b); break;
                case 'bring': handles.get(a).focus(); break;
                case 'unfocus': handles.get(a).unfocus(b === undefined ? undefined : {target: components.get(b) ?? null}); break;
                case 'resize': terminal.columns = a; terminal.rows = b; terminal.resize(); break;
                case 'showHardware': tui.setShowHardwareCursor(a); break;
                case 'clearOnShrink': tui.setClearOnShrink(a); break;
                case 'input': terminal.input(a); break;
                case 'inspect': {
                    const h = handles.get(a), bound = h?.getBounds();
                    events.push(['inspect', tui.getFocusedComponent()?.id ?? null,
                        h?.isFocused() ?? false, h?.isHidden() ?? false, tui.hasOverlay(), tui.fullRedraws,
                        bound ? [bound.row, bound.col, bound.width, bound.height] : null]);
                    break;
                }
                case 'mouse': {
                    const event = {type: b, button: 'left', x: c, y: d, screenX: c, screenY: d,
                        width: terminal.columns, height: terminal.rows, shift: false, alt: false, ctrl: false};
                    const result = a === 'overlay' ? tui.dispatchMouseToOverlay(event) : {hit: true, result: tui.handleMouse(event)};
                    events.push(['dispatch', result.hit, result.result?.target.component.id ?? null, result.result?.focusTarget?.id ?? null]);
                    break;
                }
                case 'listeners': {
                    tui.addInputListener((data) => data === 'rewrite' ? {data: 'changed'} : data === 'skip' ? {consume: true} : undefined);
                    tui.onTerminalColorSchemeChange((scheme) => events.push(['scheme', scheme]));
                    tui.onDebug = () => events.push(['debug']);
                    break;
                }
                case 'notifyColors': tui.setTerminalColorSchemeNotifications(a); break;
                default: throw Error(`Unknown operation ${op}`);
            }
            return [writes.splice(0), events.splice(0)];
        });
        return {name, options, steps, expected};
    } finally {
        [process.nextTick, globalThis.setTimeout, globalThis.clearTimeout] = original;
    }
}

const sender = {pid: 1234, time: 1730000000, token: 'fixture-only'};
const protocol = [
    ...[
        {state: 'blocked', app: 'felan+dev', kind: 'permission', message: '\uFEFF review\x1b\n now '},
        {state: 'working', app: 'bad space', kind: 'auth', message: 'é'.repeat(1023) + '💡'},
        {state: 'done', app: 'a'.repeat(32)},
        {state: 'clear'},
    ].map((input) => ['status', input, formatProgramStatus(input)]),
    ...['\x1b]7501;?\x07', '\x1b]7501;?:a=b\x1b\\', '\x1b]7501;?\x1bNO\x07', '\x1b]7501;!\x07'].map((input) => ['reply', input, isProgramStatusReply(input)]),
    ...[
        {argv: ['felan', '--foo', '', '💡'], cwd: '/foo/bar'}, {argv: ['/bin/run']},
        {argv: ['bin/run']}, {argv: ['-run']}, {argv: ['felan', '\x07']},
        {argv: ['felan'], cwd: 'relative'}, {argv: []}, {argv: Array(65).fill('foo')},
        {argv: ['felan', 'é'.repeat(800)]},
    ].map((input) => ['resume', input, formatProgramResume(input, sender) ?? null]),
    ['resumeClear', null, formatProgramResumeClear(sender)],
    ...['\x1b[?7u', '\x1b[?0u', '\x1b[?;11c', '\x1b[?c', '\x1b[?99', 'u'].map((input) => {
        const reply = parseKeyboardProtocolNegotiationSequence(input);
        return ['keyboard', input, reply?.type === 'kitty-flags' ? reply.flags !== 0 : reply?.type ?? null];
    }),
];

const writeRows = (file, rows) => writeFileSync(fileURLToPath(new URL(file, import.meta.url)), rows.map((row) => JSON.stringify(row)).join('\n') + '\n');
if (!process.argv.includes('--alternate-only')) {
    const recordings = cases.map(record);
    writeRows('screen.jsonl', recordings);
    writeRows('protocol.jsonl', protocol);
    console.log(`${recordings.length} screen cases, ${recordings.reduce((n, item) => n + item.steps.length, 0)} steps, ${recordings.reduce((n, item) => n + item.expected.reduce((sum, [writes]) => sum + writes.length, 0), 0)} writes, ${protocol.length} protocol cases`);
}
await recordAlternate(dist, writeRows);
