import { writeFileSync } from 'node:fs';

if (process.versions.node.split('.')[0] !== '22') throw new Error('Use Node.js 22 to record these cases.');
process.env.HOME = '/home/example';
const dist = new URL('../../../original/node_modules/.pnpm/@earendil-works+pi-tui@1.10.0/node_modules/@earendil-works/pi-tui/dist/', import.meta.url);
const load = path => import(new URL(`${path}.js`, dist));
const widget = name => load(`components/${name}`);
const { Text } = await widget('text');
const { TruncatedText } = await widget('truncated-text');
const { Spacer } = await widget('spacer');
const { Box } = await widget('box');
const { SelectList } = await widget('select-list');
const { VStack } = await widget('v-stack');
const { HStack } = await widget('h-stack');
const { ScrollView } = await widget('scroll-view');
const { MouseRegion } = await widget('mouse-region');
const { Loader } = await widget('loader');
const { CancellableLoader } = await widget('cancellable-loader');
const { Image, setImageTranscoder } = await widget('image');
const { AltScreenFlashContainer } = await widget('alt-screen-flash');
const { setCapabilities, setCellDimensions } = await load('terminal-image');
const { dispatchMouseEvent, CURSOR_MARKER } = await load('tui');
const { renderLayoutFrame, getLayoutBoxesAt, getScrollViewBox, getScrollViewsAt, getScrollbarGeometry } = await load('layout');

const style = sgr => sgr == null ? undefined : text => `\x1b[${sgr}m${text}\x1b[0m`;
const item = (value, label, description) => ({ value, label, description });
const items = [
    item('alpha', 'Alpha界e\u0301', ' first\r\n\nline '), item('alphabet', '', 'second description'),
    item('beta', '\x1b[36mBravo\x1b[39m', 'a longer description with emoji 👩‍💻 and a wide end'),
    item('gamma', 'Γειά', ' \r\n '), item('tail', 'end', ''), item('İstanbul', 'İstanbul', 'dotted I'),
    item('ΟΣ', 'Greek'), item('omega', 'very long label with three words and 界界界界界'),
];
const png = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVQIHWP4z8DwHwAFgAI/ScLbtAAAAABJRU5ErkJggg==';
const text = '\x1b[31mred red\x1b[39m\t界e\u0301👨‍👩‍👧‍👦\n\nnext\n';
const sentence = ['first', 'two', '界三', 'e\u0301 fourth', '', 'fifth', 'six', 'seven', '八', 'ninth wraps in Text', 'ten'];
const widths = [1, 2, 3, 7, 11, 40, 41, 44, 55, 80, 200];
const cases = [
    ['text', widths, null, [
        ['text', 'root', text, 2, 1, 44], ['setText', 'root', text], ['setPaddingX', 'root', 6],
        ['setCustomBgFn', 'root', 45], ['setCustomBgFn', 'root', null], ['invalidate', 'root'],
        ['setText', 'root', '\uFEFF \t\r\n'], ['setText', 'root', ''], ['setText', 'root', '😀e\u0301 with\ttabs\t\tend'],
        ['text', 'root'],
    ]],
    ['truncated-and-spacer', widths, null, [
        ['truncated', 'root', text, 2, 1], ['invalidate', 'root'], ['truncated', 'root', ''],
        ['truncated', 'root', '👨‍👩‍👧‍👦e\u0301\r\n second line'], ['spacer', 'root'], ['setLines', 'root', 0],
        ['setLines', 'root', 3], ['invalidate', 'root'], ['spacer', 'root', 2],
    ]],
    ['box-and-mouse-region', widths, null, [
        ['box', 'root', 1, 1, 44], ['box', 'nest', 2, 0, 45], ['fixed', 'content', ['界','e\u0301','last']],
        ['region', 'inner', 'content', 'press'], ['region', 'outer', 'inner', 'all'],
        ['add', 'nest', 'outer'], ['add', 'root', 'nest'], ['spacer', 'empty', 0], ['add', 'root', 'empty'],
        ['mouse', 'root', 'press', 3, 2], ['mouse', 'root', 'move', 3, 1], ['mouse', 'root', 'press', 0, 0],
        ['mouse', 'outer', 'press', 0, 2], ['mouse', 'outer', 'move', 1, 0],
        ['setBgFn', 'root', 46], ['setBgFn', 'root', null], ['setPaddingX', 'root', 0],
        ['setLines', 'empty', 2], ['invalidate', 'root'], ['remove', 'root', 'nest'], ['remove', 'root', 'nest'],
        ['clear', 'root'], ['box', 'root'],
    ]],
    ['select', widths, null, [
        ['select', 'root', items, 3], ['key', 'root', '\x1b[A'], ['key', 'root', '\x1b[B'],
        ['key', 'root', '\x1b[6~'], ['key', 'root', '\x1b[5~'], ['key', 'root', '\r'],
        ['setSelectedIndex', 'root', 99], ['mouse', 'root', 'wheel', 0, 0, 3], ['mouse', 'root', 'wheel', 0, 0, -2],
        ['mouse', 'root', 'move', 0, 0], ['mouse', 'root', 'press', 0, 0], ['mouse', 'root', 'click', 0, 0],
        ['mouse', 'root', 'click', 0, 3], ['mouse', 'root', 'press', 0, -1],
        ['setSelectedIndex', 'root', -9], ['setFilter', 'root', 'ALPHA'], ['key', 'root', '\x1b[A'],
        ['mouse', 'root', 'click', 0, 0], ['setFilter', 'root', 'i\u0307'], ['setFilter', 'root', 'ος'],
        ['setFilter', 'root', 'missing'], ['key', 'root', '\x1b[B'], ['key', 'root', '\x1b[5~'],
        ['key', 'root', '\r'], ['key', 'root', '\x1b'], ['key', 'root', '\x03'], ['mouse', 'root', 'click', 0, 0],
        ['setFilter', 'root', ''], ['invalidate', 'root'], ['key', 'root', 'q'],
    ]],
    ['select-columns', widths, null, [
        ['select', 'root', items, 10, { minPrimaryColumnWidth: 18, maxPrimaryColumnWidth: 8, custom: true }],
        ['setSelectedIndex', 'root', 2], ['select', 'root', items, 2, { maxPrimaryColumnWidth: 25 }],
        ['select', 'root', items, 0, { minPrimaryColumnWidth: -2 }], ['select', 'root', [], 5],
        ['select', 'root', items, 11, { minPrimaryColumnWidth: 40 }],
    ]],
    ...['stretch', 'start', 'center', 'end'].flatMap(align => [null, 6].map(height => [
        `stacks-${align}-${height ?? 'raw'}`, [1, 7, 11, 40, 200], height, [
            ['fixed', 'one', ['\x1b[35mabc界\x1b[0m', 'hello', 'world']], ['text', 'two', '界e\u0301\n二', 0, 0, 46],
            ['box', 'box', 1, 1, 44], ['add', 'box', 'two'], ['fixed', 'c', ['A', 'B', CURSOR_MARKER + 'cursor']],
            ['hstack', 'h', 1, align, [['one', { basis: 8, grow: 1, shrink: 2, maxSize: 13 }], ['box', { basis: 'auto', minSize: 1, shrink: 1 }]]],
            ['vstack', 'root', 1, align, [['c', { basis: 1, shrink: 0 }], ['h', { grow: 1 }]]],
            ['add', 'h', 'c', { basis: 2, visibleAt: [9, 5], grow: 3 }], ['add', 'root', 'two', { basis: 2, minSize: 2 }],
            ['invalidate', 'root'], ['remove', 'h', 'box'], ['clear', 'h'],
        ],
    ])),
    ['scroll-raw', widths, null, [
        ['fixed', 'document', sentence], ['scroll', 'root', 'document', { scrollbar: 'always' }],
        ['updateLayout', 'root', 11, 3], ['scrollToEnd', 'root'], ['scrollToStart', 'root'],
        ['setScrollbar', 'root', 'hidden'], ['invalidate', 'root'],
    ]],
    ['scroll-layout', widths, 4, [
        ['fixed', 'document', ['\x1b]133;A\x07\x1b]133;C\x1b\\' + sentence[0], '\x1b[46m界界e\u0301 and wide\x1b[0m', ...sentence.slice(2)]],
        ['scroll', 'root', 'document', { axis: 'vertical', follow: 'end', primary: true, overscroll: 'contain', scrollbar: 'auto', scrollbarHideDelayMs: 42, colors: [90, 93] }],
        ['scrollBy', 'root', -2, true], ['reuse'], ['setScrollbarActive', 'root', true], ['setScrollbarActive', 'root', false],
        ['timeouts'], ['scrollTo', 'root', 500, true], ['scrollToStart', 'root'], ['scrollBy', 'root', -20],
        ['scrollToEnd', 'root'], ['setScrollbar', 'root', 'always'], ['setScrollbar', 'root', 'hidden'],
        ['setScrollbarActive', 'root', true], ['setScrollbar', 'root', 'auto'], ['scrollTo', 'root', 1.8],
        ['setScrollbarActive', 'root', false], ['timeouts'],
    ]],
    ['nested-scroll', [1, 7, 40, 200], 3, [
        ['fixed', 'document', sentence], ['scroll', 'inner', 'document', { scrollbar: 'always', primary: true }],
        ['vstack', 'mid', 1, 'stretch', [['inner', { basis: 5 }]]], ['scroll', 'root', 'mid', { scrollbar: 'always' }],
        ['scrollToEnd', 'inner'], ['scrollToEnd', 'root'], ['scrollToStart', 'inner'], ['scrollToStart', 'root'],
    ]],
    ['loader', widths, null, [
        ['loader', 'root'], ['ticks', 'root', 1], ['ticks', 'root', 8], ['ticks', 'root', 1],
        ['setMessage', 'root', 'Wait 界e\u0301\t👩‍💻'], ['stop', 'root'], ['ticks', 'root', 2], ['start', 'root'],
        ['setIndicator', 'root', { frames: ['\x1b[35m界\x1b[0m', 'e\u0301', '👩‍💻'], intervalMs: 17 }],
        ['ticks', 'root', 1], ['setPaddingX', 'root', 4], ['setCustomBgFn', 'root', 44],
        ['setText', 'root', 'manual text'], ['invalidate', 'root'], ['setIndicator', 'root', { frames: [] }],
        ['setIndicator', 'root', { frames: ['one frame'] }], ['setIndicator', 'root', { intervalMs: 0 }],
        ['setIndicator', 'root', null], ['setMessage', 'root', ''], ['stop', 'root'],
    ]],
    ['cancellable', widths, null, [
        ['cancellable', 'root', 'Do work', { frames: ['.','..'], intervalMs: 15 }],
        ['key', 'root', 'q'], ['key', 'root', '\x1b'], ['ticks', 'root', 1], ['key', 'root', '\x03'],
        ['dispose', 'root'], ['ticks', 'root', 1],
    ]],
    ['image', widths, null, [
        ['image', 'root', png, 'image/png', { filename: '/home/example/界 image.png', maxWidthCells: 14, maxHeightCells: 4, imageId: 7 }, [70, 50]],
        ['capabilities', null, true], ['invalidate', 'root'], ['capabilities', 'kitty'], ['invalidate', 'root'],
        ['capabilities', 'iterm2'], ['cells', 8, 16], ['invalidate', 'root'],
        ['image', 'jpeg', 'Zml4dHVyZQ==', 'image/jpeg', { imageId: 123 }, [300, 240]],
        ['box', 'root', 0, 0], ['add', 'root', 'jpeg'], ['capabilities', 'kitty'], ['invalidate', 'root'],
        ['transcoder', 'fail'], ['invalidate', 'root'], ['invalidate', 'root'],
        ['transcoder', png], ['invalidate', 'root'], ['image', 'jpeg2', 'Zml4dHVyZQ==', 'image/jpeg', { imageId: 124 }],
        ['add', 'root', 'jpeg2'], ['transcoder', null], ['invalidate', 'root'],
        ['image', 'root', '', 'application/octet-stream'],
    ]],
    ['kitty-crop', [7, 20, 200], 3, [
        ['capabilities', 'kitty'], ['image', 'image', png, 'image/png', { maxHeightCells: 12, imageId: 42 }, [80, 400]],
        ['fixed', 'document', sentence], ['vstack', 'stack', 0, 'start', [['image', {}], ['document', {}]]],
        ['scroll', 'root', 'stack'], ['scrollBy', 'root', 1], ['scrollBy', 'root', 2], ['scrollToEnd', 'root'], ['scrollToStart', 'root'],
    ]],
    ['image-transcoder-lru', [20], null, [
        ['capabilities', 'kitty'], ['transcoder', png],
        ...Array.from({ length: 32 }, (_, i) => ['image', 'root', Buffer.from(`source ${i}`).toString('base64'), 'image/jpeg', { imageId: 321 }]),
        ...[0, 32, 0, 1].map(i => ['image', 'root', Buffer.from(`source ${i}`).toString('base64'), 'image/jpeg', { imageId: 321 }]),
    ]],
    ['empty-scroll', [0, 1, 200], 0, [
        ['spacer', 'empty', 0], ['scroll', 'root', 'empty', { follow: 'end', scrollbar: 'always' }],
        ['scrollTo', 'root', 20, true], ['setLines', 'empty', 3], ['scrollToStart', 'root'],
        ['scrollToEnd', 'root'], ['setLines', 'empty', 0],
    ]],
    ['flash', widths, null, [
        ['flash-container', 'root'], ['flash', 'root', 'One 界e\u0301'], ['flash', 'root', '\x1b[31mred\x1b[0m', -1],
        ['flash', 'root', '', 420], ['invalidate', 'root'], ['expireFlash', 'root', 1], ['expireFlash', 'root', 2],
        ['timeouts'], ['flash', 'root', 'Again', 17],
        ['dispose', 'root'], ['timeouts'],
    ]],
];

function run([name, , height, steps], width) {
    const nodes = new Map();
    const identity = node => [...nodes].find(([, candidate]) => candidate === node)?.[0] ?? null;
    const effects = [];
    const request = () => effects.push('render');
    const timers = new Map();
    const flashTimers = new Map();
    let nextTimer = 0;
    const native = [globalThis.setTimeout, globalThis.clearTimeout, globalThis.setInterval, globalThis.clearInterval];
    const arm = (fn, delay, repeat) => {
        const timer = { id: nextTimer++, unref() {} };
        timers.set(timer, { fn, delay, repeat });
        return timer;
    };
    globalThis.setTimeout = (fn, delay) => arm(fn, delay, false);
    globalThis.setInterval = (fn, delay) => arm(fn, delay, true);
    globalThis.clearTimeout = globalThis.clearInterval = timer => { timers.delete(timer); };
    const runTimers = repeat => {
        for (const [timer, task] of timers) {
            if (task.repeat !== repeat) continue;
            if (!repeat) timers.delete(timer);
            task.fn();
        }
    };
    setCapabilities({ images: null, trueColor: false, hyperlinks: false });
    setCellDimensions({ widthPx: 9, heightPx: 18 });
    setImageTranscoder(undefined);
    const get = id => nodes.get(id);
    const add = (id, value) => { nodes.set(id, value); };
    const opts = ({ visibleAt, ...options } = {}) => visibleAt ? {
        ...options, visible: view => view.width >= visibleAt[0] && view.height >= visibleAt[1],
    } : options;
    const fixed = lines => ({ render: () => lines, invalidate() {} });
    const indicator = x => x ?? undefined;
    const dimension = x => x ? { widthPx: x[0], heightPx: x[1] } : undefined;
    let previousFrame;
    const geometry = (box, includeHidden) => {
        const g = getScrollbarGeometry(box, includeHidden);
        return g ? [g.column, g.trackTop, g.trackHeight, g.thumbTop, g.thumbHeight, g.maxScrollTop] : null;
    };
    const rect = r => [r.x, r.y, r.width, r.height];
    const tree = box => [identity(box.component), identity(box.parent?.component), rect(box.rect), rect(box.clip), box.layer, box.lineOffset ?? 0,
        box.scrollContentLines?.length ?? null, geometry(box, false), geometry(box, true), box.children.map(tree)];
    const outputs = [];
    try {
        for (const [op, id, ...args] of steps) {
            const node = get(id);
            let result = null;
            switch (op) {
                case 'text': add(id, new Text(args[0], args[1], args[2], style(args[3]))); break;
                case 'truncated': add(id, new TruncatedText(...args)); break;
                case 'spacer': add(id, new Spacer(...args)); break;
                case 'box': add(id, new Box(args[0], args[1], style(args[2]))); break;
                case 'fixed': add(id, fixed(args[0])); break;
                case 'region': add(id, new MouseRegion(get(args[0]), event => {
                    effects.push(['mouse', id, event.type, event.x, event.y, event.width, event.height, event.shift]);
                    if (args[1] === 'all' || event.type === args[1]) return { capture: true, focus: true, render: false };
                })); break;
                case 'vstack': case 'hstack': {
                    const ctor = op === 'vstack' ? VStack : HStack;
                    add(id, new ctor(args[2].map(([child, options]) => ({ component: get(child), ...opts(options) })), { gap: args[0], align: args[1] }));
                    break;
                }
                case 'select': {
                    const { custom, ...layout } = args[2] ?? {};
                    if (custom) layout.truncatePrimary = ({ text, maxWidth, columnWidth, item, isSelected }) => `${isSelected ? '*' : '-'}${maxWidth}/${columnWidth}:${text}:${item.value}界`;
                    const select = new SelectList(args[0], args[1], { selectedPrefix: style(31), selectedText: style(32), description: style(33), scrollInfo: style(34), noMatch: style(35) }, layout);
                    select.onSelect = item => effects.push(['select', item.value]);
                    select.onSelectionChange = item => effects.push(['change', item.value]);
                    select.onCancel = () => effects.push('cancel');
                    add(id, select);
                    break;
                }
                case 'scroll': {
                    const { colors, ...options } = args[1] ?? {};
                    if (colors) [options.scrollbarTrackStyle, options.scrollbarThumbStyle] = colors.map(style);
                    add(id, new ScrollView(get(args[0]), options));
                    break;
                }
                case 'loader': case 'cancellable': {
                    const ctor = op === 'loader' ? Loader : CancellableLoader;
                    const loader = new ctor({ requestRender: request, terminal: { rows: 24 } }, style(36), style(37), args[0], indicator(args[1]));
                    if (op === 'cancellable') loader.onAbort = () => effects.push('abort');
                    add(id, loader);
                    break;
                }
                case 'image': add(id, new Image(args[0], args[1], { fallbackColor: style(35) }, args[2], dimension(args[3]))); break;
                case 'capabilities': setCapabilities({ images: id, trueColor: false, hyperlinks: args[0] ?? false }); break;
                case 'cells': setCellDimensions({ widthPx: id, heightPx: args[0] }); break;
                case 'transcoder': setImageTranscoder(id == null ? undefined : (data, mime) => {
                    effects.push(['transcode', data, mime]);
                    return id === 'fail' ? null : id;
                }); break;
                case 'flash-container': add(id, new AltScreenFlashContainer(request)); break;
                case 'flash': {
                    node.flash(...args);
                    const entry = node.entries.at(-1);
                    flashTimers.set(entry.id, entry.timer);
                    result = [entry.id, timers.get(entry.timer).delay];
                    break;
                }
                case 'expireFlash': {
                    const timer = flashTimers.get(args[0]);
                    const task = timers.get(timer);
                    timers.delete(timer);
                    task?.fn();
                    break;
                }
                case 'add': node.addChild(get(args[0]), opts(args[1])); break;
                case 'remove': node.removeChild(get(args[0])); break;
                case 'setCustomBgFn': case 'setBgFn': node[op](style(args[0])); break;
                case 'setIndicator': node.setIndicator(indicator(args[0])); break;
                case 'ticks': for (let n = 0; n < args[0]; n++) runTimers(true); break;
                case 'timeouts': runTimers(false); break;
                case 'updateLayout': node.updateLayout(args[0], args[1], request); break;
                case 'scrollTo': node.scrollTo(args[0], { disableFollow: args[1] }); break;
                case 'scrollBy': result = node.scrollBy(args[0]); break;
                case 'key': node.handleInput(args[0]); break;
                case 'mouse': {
                    const [type, x, y, wheelDelta] = args;
                    const mouse = dispatchMouseEvent(node, { type, x, y, screenX: x + 3, screenY: y + 4, width, height: 14,
                        button: type === 'wheel' ? 'none' : 'left', shift: true, alt: false, ctrl: false, wheelDelta });
                    if (mouse) {
                        const { target } = mouse;
                        result = [!!mouse.handled, !!mouse.capture, !!mouse.focus, mouse.render ?? null,
                            identity(target.component), target.originX, target.originY, target.width, target.height, identity(mouse.focusTarget)];
                    }
                    break;
                }
                case 'reuse': break;
                default: node[op](...args);
            }
            const root = get('root');
            let rendered = null;
            if (root && height != null) {
                const reuse = op === 'reuse' || (op === 'scrollBy' && args[1]);
                const frame = renderLayoutFrame(root, width, height, request, reuse ? previousFrame?.renderCache : undefined);
                previousFrame = frame;
                const points = [[0, 0], [frame.width - 1, frame.height - 1], [1, 1], [0, frame.height]];
                const paths = points.map(([x, y]) => [getLayoutBoxesAt(frame, x, y).map(box => identity(box.component)), getScrollViewsAt(frame, x, y).map(identity)]);
                const primary = frame.primaryScrollView;
                rendered = [frame.lines, tree(frame.root), identity(primary), primary ? rect(getScrollViewBox(frame, primary).rect) : null, paths];
            } else if (root) {
                rendered = root.render(width);
            }
            const interval = [...timers.values()].find(timer => timer.repeat)?.delay ?? null;
            const state = [];
            for (const [label, part] of nodes) {
                if (part instanceof SelectList) state.push([label, part.getSelectedItem()?.value ?? null]);
                else if (part instanceof ScrollView) state.push([label, part.scrollTop, part.isFollowingEnd, part.viewportHeight, part.scrollbar, part.isScrollbarVisible, part.isScrollbarActive, timers.get(part.scrollbarHideTimer)?.delay ?? null, part.primary, part.overscroll]);
                else if (part instanceof Image) state.push([label, part.getImageId() ?? null]);
                else if (part instanceof CancellableLoader) state.push([label, part.aborted, part.signal.aborted, interval]);
                else if (part instanceof Loader) state.push([label, interval]);
            }
            outputs.push([rendered, result, effects.splice(0), state]);
        }
    } finally {
        [globalThis.setTimeout, globalThis.clearTimeout, globalThis.setInterval, globalThis.clearInterval] = native;
    }
    return [name, width, height, steps, outputs];
}

const records = cases.flatMap(test => test[1].map(width => run(test, width)));
writeFileSync(new URL('widgets.jsonl', import.meta.url), records.map(record => JSON.stringify(record)).join('\n') + '\n');
console.log(`Recorded ${records.length} cases and ${records.reduce((sum, record) => sum + record[3].length, 0)} steps under ${process.version}.`);
