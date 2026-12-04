export async function recordAlternate(dist, writeRows) {
    const { TuiAltScreen } = await import(new URL('tui-alt-screen.js', dist));
    const { CURSOR_MARKER, renderFakeCursor } = await import(new URL('tui.js', dist));
    const { ScrollView } = await import(new URL('components/scroll-view.js', dist));
    const { SelectList } = await import(new URL('components/select-list.js', dist));
    const { VStack } = await import(new URL('components/v-stack.js', dist));
    const { setCapabilities, registerKittyImageMetadata } = await import(new URL('terminal-image.js', dist));
    const { WheelScrollAccelerator } = await import(new URL('wheel-scroll.js', dist));
    const { AltScreenSearchIndex } = await import(new URL('alt-screen-search.js', dist));
    const up = '\x1b[5~', down = '\x1b[6~', top = '\x1b[1;5H', bottom = '\x1b[1;5F';
    const open = '\x1b[102;6u', previous = '\x1b[103;6u', next = '\r', cancel = '\x1b';
    const focusOut = '\x1b[O', focusIn = '\x1b[I';
    const rows = Array.from({length: 24}, (_, i) => `row-${i} ${i % 3 ? 'note' : 'find'}`);
    const key = (data, time = 0) => ['input', data, time];
    const mouse = (button, x, y, release = false, time = 0) => key(`\x1b[<${button};${x};${y}${release ? 'm' : 'M'}`, time);
    const flush = ['flush'];
    const inspect = ['inspect'];
    const zoom = (a, b, c, d) => [['resize', a, b], flush, inspect, ['resize', c, d], flush, inspect];
    const scenarios = [
        ['implicit-follow-and-diff', { columns: 18, rows: 5, countDraws: true }, [
            ['start'], ['add', 'doc', ['short', 'plain']], flush, inspect,
            ['set', 'doc', rows.slice(0, 10)], ['request'], flush, inspect,
            ['set', 'doc', rows.slice(0, 12)], ['request'], flush, inspect,
            key(up), flush, key(up), flush, inspect,
            ['set', 'doc', rows.slice(0, 15)], ['request'], flush, inspect,
            key(down), flush, key(bottom), flush, inspect, ['view'], flush,
            ['force'], flush, ['stop', false],
        ]],
        ['resizes-at-top-middle-and-bottom', {columns: 24, rows: 6}, [
            ['start'], ['add', 'doc', rows], flush,
            ...zoom(17, 4, 28, 8), key(top), flush, ...zoom(16, 5, 25, 7),
            key(down), flush, key(down), flush, ...zoom(15, 5, 27, 8),
            key(bottom), flush, ...zoom(20, 3, 32, 8), ['stop', true],
        ]],
        ['wheel-acceleration-and-alt', {columns: 24, rows: 5, wheel: 'auto', countDraws: true}, [
            ['start'], ['add', 'doc', rows], flush,
            mouse(64, 2, 2, false, 1), flush, inspect,
            mouse(64, 2, 2, false, 20), flush, inspect,
            mouse(64, 2, 2, false, 3), flush, inspect,
            mouse(64, 2, 2, false, 40), flush, inspect,
            mouse(65, 2, 2, false, 20), flush, inspect,
            mouse(73, 2, 2, false, 300), flush, inspect,
            ['wheel', 2], key('\x1b[M`##'), flush, inspect,
            ['stop', true],
        ]],
        ...['always', 'auto'].map(scrollbar => [`scrollbar-${scrollbar}`, {columns: 22, rows: 7}, [
            ['start'], ['scroll-root', rows, scrollbar, ['footer']], flush, inspect,
            mouse(35, 22, 6), flush,
            mouse(0, 22, 6), flush, mouse(32, 22, 3), flush, inspect,
            mouse(32, 22, 1), flush, mouse(0, 22, 1, true), flush, inspect,
            mouse(0, 22, 4), flush, inspect, mouse(0, 22, 4, true), flush,
            mouse(35, 2, 3), flush, ['advance', 700], flush, inspect, ['stop', true],
        ]]),
        ['overlays-focus-and-capture', {columns: 23, rows: 7}, [
            ['start'], ['scroll-root', rows, 'hidden', ['screen footer'], true], ['focus', 'footer'], flush,
            mouse(0, 3, 7), mouse(0, 3, 7, true), flush,
            mouse(0, 3, 7), mouse(32, 2, 4), mouse(0, 2, 4, true), flush,
            ['overlay', 'dialog', ['choose'], true, false], flush, inspect,
            key(up), key('x'), flush, mouse(0, 2, 2), mouse(0, 2, 2, true), flush,
            key(focusOut), key(focusIn), flush, ['hide', 'dialog'], flush, inspect, key(up), flush,
            ['overlay', 'hint', ['notice'], false, true], flush, inspect,
            mouse(0, 2, 2), mouse(0, 2, 2, true), flush, ['hide', 'hint'], flush, ['stop', true],
        ]],
        ['select-list-overlay', {columns: 30, rows: 7}, [
            ['start'], ['add', 'doc', rows], flush,
            ['select-list', ['Alpha', 'Beta', 'Gamma', 'Delta', 'Epsilon']], flush,
            key(down), flush, inspect, key('\x1b[A'), flush,
            mouse(0, 3, 3), mouse(0, 3, 3, true), flush,
            key(next), flush, key(cancel), flush, ['hide', 'list'], flush, ['stop', true],
        ]],
        ['resize-every-viewport-offset', {columns: 24, rows: 5}, [
            ['start'], ['add', 'doc', rows.slice(0, 10)], flush,
            ...Array.from({ length: 6 }, (_, offset) => [key(top), ['scroll', offset], flush,
                ...zoom(23, 4, 24, 5)]).flat(), ['stop', true],
        ]],
        ['flash-stack-and-expiry', {columns: 17, rows: 5}, [
            ['start'], ['add', 'doc', rows], flush, ['flash', 'first', 75], flush,
            ['flash', 'next', 250], flush, ['advance', 76], flush, ['advance', 175], flush,
            ['flash', 'discarded', 250], flush, ['stop', true], ['start'], flush, ['stop', true],
        ]],
        ['search-navigation-and-cross-row', {columns: 46, rows: 7}, [
            ['start'], ['scroll-root', ['long first line', '\x1b[31mFiNd\x1b[39m this', 'next row', 'other text', ...rows, 'CAFÉ 🎉', 'end'], 'hidden', ['compose']], ['focus', 'footer'], flush,
            key(top), flush, key(open), flush, inspect,
            ...Array.from('find', letter => [key(letter), flush]).flat(),
            key(next), flush, inspect, key(next), flush, key(previous), flush, inspect,
            mouse(35, 43, 4), flush, mouse(0, 43, 4), flush,
            key('\x15'), flush, key('\x1b[200~this next\x1b[201~'), flush, inspect,
            key('\x15'), key('z'), flush, inspect, key(cancel), flush, inspect, key('x'), flush, key(open), flush, ['stop', true],
        ]],
        ['selection-copy-autoscroll-and-focus-out', {columns: 22, rows: 5}, [
            ['start'], ['add', 'doc', rows], flush, key(top), flush,
            mouse(0, 1, 2), flush, mouse(32, 6, 3), flush, inspect,
            mouse(0, 6, 3, true), flush, inspect,
            ['advance', 1001], flush, ['reset-selection'], ['request'], flush,
            mouse(0, 2, 2), mouse(0, 2, 2, true), flush,
            mouse(0, 2, 2), mouse(0, 2, 2, true), flush, inspect,
            mouse(0, 2, 2), mouse(0, 2, 2, true), flush, inspect,
            ['copy-on-select', false], ['reset-selection'], ['request'], flush,
            mouse(0, 2, 3), mouse(32, 3, 5), flush, ['advance', 51], flush, inspect,
            key(focusOut), flush, inspect, ['stop', true],
        ]],
        ['semantic-prompts-and-jump-label', {columns: 25, rows: 6, endLabel: true}, [
            ['start'], ['add', 'doc', rows.map((line, i) => i % 4 === 0 ? `\x1b]133;A\x07${line}` : line)], flush,
            key('\x1b[1;5A'), flush, inspect, key('\x1b[1;5A'), flush, inspect, key('\x1b[1;5B'), flush, inspect,
            mouse(0, 13, 6), flush, inspect, ['stop', true],
        ]],
        ['suspend-resume-cursor-and-mouse-disabled', {columns: 11, rows: 4, mouse: false, hardware: true}, [
            ['start'], ['add', 'doc', ['text', `cursor ${CURSOR_MARKER}${renderFakeCursor('X')}`, 'last line']], flush,
            ['suspend-signal'], ['stop', true], ['start'], flush,
            ['hardware', false], flush, ['stop', false],
        ]],
        ['button-motion-kitty-and-resize', {columns: 18, rows: 4, buttonMotion: true, images: 'kitty'}, [
            ['start'], ['register-kitty'], ['add', 'doc', ['hi', '\x1b_Ga=T,i=7,c=4,r=2;AAAA\x1b\\', 'covered', 'tail']], flush,
            ['set', 'doc', ['hi', '\x1b_Ga=T,i=7,c=4,r=2;AAAA\x1b\\', 'changed', 'tail']], ['request'], flush,
            ['resize', 20, 5], flush, ['stop', true],
        ]],
        ['iterm-suppression', {columns: 18, rows: 4, images: 'iterm2'}, [
            ['add', 'doc', ['text']], ['start'], flush, ['stop', true],
        ]],
    ];

    function record([name, options, steps]) {
        let now = 100;
        const events = [], writes = [], ticks = [];
        const timers = new Map();
        const components = new Map(), handles = new Map();
        const terminal = {
            columns: options.columns, rows: options.rows,
            start(input, resize) { this.input = input; this.resize = resize; events.push(['start']); },
            stop() { events.push(['stop']); },
            write(value) { writes.push(value); },
            hideCursor() { this.write('\x1b[?25l'); },
            showCursor() { this.write('\x1b[?25h'); },
        };
        const component = (id, lines, pointer = false) => {
            const item = {
                id, lines, focused: false,
                render(width) { if (options.countDraws) events.push(['render', id, width]); return this.lines; },
                invalidate() { events.push(['invalidate', id]); },
                handleInput(data) { events.push(['input', id, data]); },
            };
            if (pointer) item.handleMouse = event => {
                events.push(['mouse', id, event.type, event.x, event.y, event.width, event.height, event.clickCount ?? null]);
                return { focus: true, capture: true };
            };
            components.set(id, item);
            return item;
        };
        const previous = [process.nextTick, globalThis.setTimeout, globalThis.clearTimeout, globalThis.setInterval, globalThis.clearInterval, Date.now, Object.getOwnPropertyDescriptor(performance, 'now')];
        const env = ['TERM', 'TMUX', 'ZELLIJ', 'STY', 'SSH_CONNECTION'].map(key => [key, process.env[key]]);
        const addTimer = (loop, fn, delay, args) => {
            const id = {unref() {}};
            timers.set(id, {fn: () => fn(...args), at: now + delay, render: delay <= 16, interval: loop ? delay : 0});
            return id;
        };
        const fire = (id, timer) => {
            if (timer.interval) timer.at += timer.interval;
            else timers.delete(id);
            timer.fn();
        };
        const drain = () => {
            for (let count = 0; count < 100; count++) {
                if (ticks.length) { ticks.shift()(); continue; }
                const next = [...timers].find(([, timer]) => timer.render);
                if (!next) return;
                fire(...next);
            }
            throw Error(`Unsettled scheduler in ${name}`);
        };
        process.nextTick = (fn, ...args) => { ticks.push(() => fn(...args)); };
        globalThis.setTimeout = (fn, delay, ...args) => addTimer(false, fn, delay, args);
        globalThis.setInterval = (fn, delay, ...args) => addTimer(true, fn, delay, args);
        globalThis.clearTimeout = globalThis.clearInterval = id => timers.delete(id);
        Date.now = () => now;
        Object.defineProperty(performance, 'now', {configurable: true, value: () => now});
        delete process.env.TMUX;
        delete process.env.ZELLIJ;
        delete process.env.STY;
        process.env.TERM = options.buttonMotion ? 'tmux-256color' : 'xterm-256color';
        process.env.SSH_CONNECTION = 'fixture';
        setCapabilities({images: options.images ?? null, hyperlinks: false, trueColor: false});
        try {
            const tui = new TuiAltScreen(terminal, options.hardware, undefined, {
                wheelScrollLines: options.wheel, mouse: options.mouse,
                scrollToEndIndicator: options.endLabel ? () => ' End ↓ ' : undefined,
            });
            const expected = steps.map(([op, a, b, c, d]) => {
                switch (op) {
                    case 'start': tui.start(); break;
                    case 'stop': tui.stop({preserveScreen: a}); break;
                    case 'add': tui.addChild(component(a, b)); break;
                    case 'set': components.get(a).lines = b; break;
                    case 'scroll-root': {
                        const scroll = new ScrollView(component('doc', a), {follow: 'end', primary: true, scrollbar: b, scrollbarHideDelayMs: 650});
                        tui.setLayoutRoot(new VStack([{component: scroll, basis: 0, grow: 1, minSize: 0}, {component: component('footer', c, d), shrink: 0}]));
                        break;
                    }
                    case 'scroll': tui.scrollBy(a); break;
                    case 'register-kitty': registerKittyImageMetadata({imageId: 7, columns: 4, rows: 2, widthPx: 36, heightPx: 36}); break;
                    case 'select-list': {
                        const identity = text => text;
                        const theme = {selectedPrefix: identity, selectedText: identity, description: identity, scrollInfo: identity, noMatch: identity};
                        const list = new SelectList(a.map(label => ({value: label, label})), 3, theme);
                        list.onSelect = item => events.push(['select', item.value]);
                        list.onCancel = () => events.push(['cancel']);
                        list.onSelectionChange = item => events.push(['selection-change', item.value]);
                        handles.set('list', tui.showOverlay(list, {row: 1, col: 1, width: 14}));
                        break;
                    }
                    case 'request': tui.requestRender(); break;
                    case 'view': tui.requestViewRender(); break;
                    case 'force': tui.requestRender(true); break;
                    case 'flush': drain(); break;
                    case 'resize': terminal.columns = a; terminal.rows = b; terminal.resize(); break;
                    case 'input': now += b; terminal.input(a); break;
                    case 'focus': tui.setFocus(components.get(a)); break;
                    case 'wheel': tui.setWheelScrollLines(a); break;
                    case 'copy-on-select': tui.setCopyOnSelect(a); break;
                    case 'reset-selection': tui.resetTextSelection(); break;
                    case 'overlay': handles.set(a, tui.showOverlay(component(a, b, c), {row: 1, col: 1, width: 10, nonCapturing: d})); break;
                    case 'hide': handles.get(a).hide(); break;
                    case 'hardware': tui.setShowHardwareCursor(a); break;
                    case 'flash': tui.flash(a, b); break;
                    case 'advance': {
                        now += a;
                        const due = [...timers].filter(([, timer]) => !timer.render && timer.at <= now);
                        for (const [id, timer] of due) if (timers.has(id)) fire(id, timer);
                        break;
                    }
                    case 'suspend-signal':
                        tui.setSuspendSignalHandler(() => events.push(['suspend']));
                        tui.suspendSignalListener();
                        tui.setSuspendSignalHandler(undefined);
                        break;
                    case 'inspect':
                        events.push(['inspect', tui.viewportTop, tui.isFollowingOutput, tui.getFocusedComponent()?.id ?? null, tui.hasActiveSelection(), tui.fullRedrawCount]);
                        break;
                    default: throw Error(`Unknown operation ${op}`);
                }
                return [writes.splice(0), events.splice(0)];
            });
            return {name, options, steps, expected};
        } finally {
            [process.nextTick, globalThis.setTimeout, globalThis.clearTimeout, globalThis.setInterval, globalThis.clearInterval, Date.now] = previous;
            if (previous[6]) Object.defineProperty(performance, 'now', previous[6]);
            else delete performance.now;
            for (const [key, value] of env) {
                if (value === undefined) delete process.env[key];
                else process.env[key] = value;
            }
        }
    }

    const recordings = scenarios.map(record);
    const wheel = [
        ['accelerated', 'auto', true, [[-1, 0], [-1, 3], [-1, 23], [-1, 49], [-1, 82], [1, 102], [1, 122], [1, 400]]],
        ['terminal-accelerated', 'auto', false, [[-1, 0], [-1, 23], [-1, 49], [1, 69]]],
        ['fixed-floor', 2.8, true, [[-1, 0], [-1, 23], [1, 49]]],
        ['fixed-minimum', 0, true, [[-1, 0], [1, 23]]],
    ].map(([name, lines, accelerate, steps]) => {
        const wheel = new WheelScrollAccelerator(lines, accelerate);
        return {name, lines, accelerate, steps, expected: steps.map(args => wheel.next(...args))};
    });
    const search = [
        ['styles-and-folding', ['\x1b[34mK simple\x1b[39m', 'K   SIMPLE'], ['k simple', 'K', 'no match']],
        ['wide-graphemes', ['A🎉  e\u0301', 'À Café', 'CAFÉ'], ['🎉  e\u0301', 'café', 'a', 'é']],
        ['cross-row-and-repeat', ['alpha', '  ', 'BETA alpha', 'beta'], ['ALPHA BETA', ' beta  alpha ', '', 'beta']],
    ].map(([name, lines, queries]) => {
        const search = new AltScreenSearchIndex();
        return {name, lines, queries, expected: queries.map(query => search.search(lines, query))};
    });
    writeRows('alternate.jsonl', recordings);
    writeRows('wheel.jsonl', wheel);
    writeRows('search.jsonl', search);
    console.log(`${recordings.length} alternate cases, ${recordings.reduce((n, item) => n + item.steps.length, 0)} steps, ${recordings.reduce((n, item) => n + item.expected.reduce((sum, [writes]) => sum + writes.length, 0), 0)} writes, ${wheel.length} wheel cases, ${search.length} search cases`);
}
