import { createWriteStream } from 'node:fs';
import { once } from 'node:events';
import { StringDecoder } from 'node:string_decoder';

if (process.versions.node.split('.')[0] !== '22') {
  throw new Error('Record with Node 22.');
}

const original = new URL('../../../original/node_modules/.pnpm/@earendil-works+pi-tui@1.10.0/node_modules/@earendil-works/pi-tui/dist/', import.meta.url);
const modules = await Promise.all(['keys', 'stdin-buffer', 'keybindings', 'kill-ring', 'undo-stack'].map(name => import(new URL(`${name}.js`, original))));
const [{ Key, parseKey, matchesKey, isKeyRelease, isKeyRepeat, decodeKittyPrintable, decodePrintableKey, setKittyProtocolActive, isKittyProtocolActive }, { StdinBuffer }, { TUI_KEYBINDINGS, KeybindingsManager, getKeybindings, setKeybindings, getSelectPageIndex }, { KillRing }, { UndoStack }] = modules;
const pi = await import(new URL('index.js', original));
if (pi.decodePrintableKey !== decodePrintableKey) throw new Error('Missing root printable key export.');

const esc = '\x1b';
const csi = `${esc}[`;
const units = text => text == null ? null : text.split('').map(ch => ch.charCodeAt(0));
const windowsEnv = ['WT_SESSION', 'SSH_CONNECTION', 'SSH_CLIENT', 'SSH_TTY'];
for (const key of windowsEnv) delete process.env[key];

async function write(name, cases) {
  const stream = createWriteStream(new URL(`${name}.jsonl`, import.meta.url));
  let count = 0;
  for (const row of cases) {
    if (!stream.write(`${JSON.stringify(row)}\n`)) await once(stream, 'drain');
    count++;
  }
  stream.end();
  await once(stream, 'finish');
  console.log(`${name}: ${count}`);
}

const modifierNames = ['shift', 'alt', 'ctrl', 'super'];
const special = {
  escape: [27, esc], esc: [27, esc], enter: [13, '\r'], return: [13, '\r'],
  tab: [9, '\t'], space: [32, ' '], backspace: [127, '\x7f'], clear: [57427, 'E'],
  up: [57352, 'A'], down: [57353, 'B'], right: [57351, 'C'], left: [57350, 'D'],
  home: [57356, 'H'], end: [57357, 'F'], insert: [57348, '2~'], delete: [57349, '3~'],
  pageUp: [57354, '5~'], pageDown: [57355, '6~'],
  ...Object.fromEntries([11, 12, 13, 14, 15, 17, 18, 19, 20, 21, 23, 24].map((n, i) => [`f${i + 1}`, [57364 + i, `${n}~`]])),
};
const kittyFinal = { up: 'A', down: 'B', right: 'C', left: 'D', home: 'H', end: 'F', f1: 'P', f2: 'Q', f4: 'S' };
const printable = 'abcdefghijklmnopqrstuvwxyz0123456789';
const allKeys = [...new Set([...Object.values(Key).filter(value => typeof value === 'string'), ...printable])];

function legacy(key, mod) {
  const shift = mod & 1;
  const alt = mod & 2;
  const ctrl = mod & 4;
  const specialKey = special[key];
  if (specialKey && specialKey[0] >= 57344) {
    const final = specialKey[1];
    return !mod ? `${csi}${final}` : `${csi}${final.endsWith('~') ? final.slice(0, -1) : 1};${mod + 1}${final.at(-1)}`;
  }
  if (mod === 1 && key === 'tab') return `${csi}Z`;
  if (mod === 1 && /^(enter|return)$/.test(key)) return '\n';
  let data = specialKey?.[1] ?? (shift ? key.toUpperCase() : key);
  if (ctrl && (key === 'space' || /^[a-z\[\]\\_-]$/.test(key))) data = String.fromCharCode(key === '-' ? 31 : data.charCodeAt(0) & 31);
  return (alt ? esc : '') + data;
}

function sample(name, data, ids = []) {
  const parsed = parseKey(data) ?? null;
  const candidates = [...new Set([...ids, ...(parsed ? [parsed] : []), 'ctrl+ctrl+a', 'not-a-key'])];
  return [name, data, isKittyProtocolActive(), candidates, [parsed, candidates.map(id => matchesKey(data, id)), isKeyRelease(data), isKeyRepeat(data), units(decodeKittyPrintable(data)), units(decodePrintableKey(data))]];
}

function* keyCases() {
  for (const active of [false, true]) {
    setKittyProtocolActive(active);
    for (const key of allKeys) {
      const [codepoint, final] = special[key] ?? [key.charCodeAt(0)];
      for (let mod = 0; mod < 16; mod++) {
        const parts = modifierNames.filter((_, i) => mod & (1 << i));
        const id = [...parts, key].join('+');
        const alternatives = [id, [...parts.toReversed(), key].join('+').toUpperCase(), key];
        yield sample(`legacy/${active}/${id}`, legacy(key, mod), alternatives);
        yield sample(`modify-other-keys/${active}/${id}`, `${csi}27;${mod + 1};${codepoint}~`, alternatives);
        for (const event of [1, 2, 3]) {
          const modifiers = `${mod + 1}:${event}`;
          const prefix = kittyFinal[key] ? '1' : final?.endsWith('~') ? final.slice(0, -1) : null;
          const terminal = kittyFinal[key] ?? (prefix !== null ? '~' : 'u');
          const data = prefix === null ? `${csi}${codepoint};${modifiers}u` : `${csi}${prefix};${modifiers}${terminal}`;
          yield sample(`kitty/${active}/${id}/${event}`, data, alternatives);
        }
      }
    }
  }
  setKittyProtocolActive(false);
  for (const raw of [...Array.from({ length: 128 }, (_, code) => String.fromCharCode(code)), 'é', '🙂']) {
    const code = raw.codePointAt(0);
    yield sample(`raw/${code}`, raw, ['ctrl+h', 'ctrl+i', 'ctrl+j', 'ctrl+m', 'ctrl+[', 'ctrl+_', 'backspace', 'shift+a', 'a', 'escape']);
    yield sample(`meta/${code}`, `${esc}${raw}`, ['alt+b', 'alt+f', 'alt+p', 'alt+n', 'alt+left', 'alt+right', 'alt+up', 'alt+down', 'alt+enter', 'alt+backspace', 'ctrl+alt+[']);
  }
  for (const tail of ['OA', 'OB', 'OC', 'OD', 'OH', 'OF', 'OE', 'Oe', 'Oa', 'Ob', 'Oc', 'Od', 'OM', 'OP', 'OQ', 'OR', 'OS', '[Z', '[e', '[a', '[b', '[c', '[d', '[1~', '[4~', '[7~', '[8~', '[[5~', '[[6~', '[[A', '[[B', '[[C', '[[D', '[[E', ...[2, 3, 5, 6, 7, 8].flatMap(n => [`[${n}$`, `[${n}^`])]) {
    yield sample(`legacy-alias/${tail}`, `${esc}${tail}`, ['home', 'end', 'clear', 'shift+clear', 'ctrl+clear']);
  }
  for (let cp = 57344; cp <= 57430; cp++) {
    for (const mod of [1, 2, 5, 65, 129, 193]) yield sample(`keypad/${cp}/${mod}`, `${csi}${cp};${mod}u`, ['enter', 'ctrl+enter', 'pageUp', 'insert', '+', 'shift++']);
  }
  for (const [letter, shifted] of [...printable].map(letter => [letter, letter.toUpperCase()]).concat([..."`1234567890-=[]\\;',./"].map((key, i) => [key, '~!@#$%^&*()_+{}|:"<>?'[i]]))) {
    for (const mod of [2, 4, 6, 8, 10, 194]) {
      const prefix = modifierNames.filter((_, i) => (mod - 1) & (1 << i) && i !== 0);
      const keyIds = [[...prefix, shifted.toLowerCase()].join('+'), ['shift', ...prefix, letter].join('+')];
      yield sample(`kitty-shifted/${letter}/${mod}`, `${csi}${letter.charCodeAt(0)}:${shifted.charCodeAt(0)}:120;${mod}:2u`, keyIds);
      yield sample(`modify-shifted/${letter}/${mod}`, `${csi}27;${mod};${shifted.charCodeAt(0)}~`, keyIds);
    }
  }
  for (const cp of [31, 32, 126, 127, 128, 159, 160]) {
    yield sample(`printable-boundary/kitty/${cp}`, `${csi}${cp};1u`);
    yield sample(`printable-boundary/modify-other-keys/${cp}`, `${csi}27;1;${cp}~`);
  }
  for (const cp of [127, 128, 159, 160]) {
    yield sample(`printable-shifted/kitty/${cp}`, `${csi}97:${cp};2u`);
    yield sample(`printable-shifted/modify-other-keys/${cp}`, `${csi}27;2;${cp}~`);
  }
  for (const [name, tail, ids = []] of [
    ['layout', '1089::99;5u', ['ctrl+c', 'ctrl+k']], ['layout-remapped-letter', '107::118;5u', ['ctrl+k', 'ctrl+v', 'ctrl+K']],
    ['layout-remapped-symbol', '47::91;5u', ['ctrl+/', 'ctrl+[']], ['layout-remapped-digit', '48::118;5u', ['ctrl+0', 'ctrl+v']],
    ['layout-shifted-primary', '65;2u', ['shift+a', 'a']], ['text-associated', '97;1;97:769u'], ['text-emoji', '128578;1u'],
    ['text-surrogate-kitty', '55296u'], ['text-surrogate-modify', '27;1;57343~'], ['text-control', '31u'], ['text-delete', '127u'],
    ['text-pua-kitty', '63743u'], ['text-pua-modify', '27;1;63743~'], ['text-above-unicode', '1114112u'],
    ['symbol-utf16-wrap', '65579u'], ['mod-zero', '97;0u'], ['mod-overflow', '97;4294967301u'], ['mod-overflow-modify', '27;4294967301;97~'],
    ['mod-infinity', `97;${'9'.repeat(310)}u`], ['bad-number', '-97u'], ['non-ascii-number', '９７u'],
    ['missing-modifier', '97;:3u'], ['event-without-modifier', '97:65:98:3u'], ['empty-shifted', '97:u'], ['empty-base', '97::u'],
    ['incomplete', '97;1:3'], ['unsupported-modifier', '97;33u'], ['invalid-sgr', '<35;20m'], ['sgr-mouse', '<35;20;5m'], ['x10-mouse', 'M !!'],
    ['paste-event-like', `200~abc:3u:2F${csi}201~`], ['invalid-event-like', 'garbage:3Q:2S'], ['repeat-R', '1;2:2R'],
    ['trailing-lf', '97u\n'], ['no-parameter-f1', 'P'], ['no-parameter-home', 'H'], ['leading-zero-home', '01;2H'],
  ]) yield sample(name, `${csi}${tail}`, ids);

  process.env.WT_SESSION = 'mock';
  yield sample('windows-terminal/raw-backspace', '\b', ['backspace', 'ctrl+backspace', 'ctrl+h']);
  process.env.SSH_CONNECTION = 'mock';
  yield sample('windows-terminal/ssh-backspace', '\b', ['backspace', 'ctrl+backspace', 'ctrl+h']);
  for (const key of windowsEnv) delete process.env[key];
}

function* helpers() {
  for (const [name, value] of Object.entries(Key)) {
    yield typeof value === 'function' ? [name, value('pageUp'), 'pageUp'] : [name, value];
  }
}

function captureBuffer(steps, options) {
  const originalSetTimeout = globalThis.setTimeout;
  const originalClearTimeout = globalThis.clearTimeout;
  let timer;
  globalThis.setTimeout = (callback, delay) => (timer = { callback, delay });
  globalThis.clearTimeout = id => { if (id === timer) timer = undefined; };
  try {
    const buffer = new StdinBuffer(options);
    let decoder = new StringDecoder('utf8');
    let events = [];
    buffer.on('data', data => events.push(['data', units(data)]));
    buffer.on('paste', data => events.push(['paste', units(data)]));
    return steps.map(([method, hex]) => {
      const before = timer;
      events = [];
      if (method === 'process') {
        const bytes = Buffer.from(hex, 'hex');
        const text = decoder.write(bytes);
        if (text || !bytes.length) buffer.process(text);
      } else if (method === 'end') {
        const text = decoder.end();
        if (text) buffer.process(text);
      } else if (method === 'timeout') {
        if (timer) {
          const expired = timer;
          timer = undefined;
          expired.callback();
        }
      } else if (method === 'flush') {
        events = buffer.flush().map(text => ['data', units(text)]);
      } else {
        buffer[method]();
        decoder = new StringDecoder('utf8');
      }
      return [events, units(buffer.getBuffer()), timer?.delay ?? null, timer !== undefined && before !== timer];
    });
  } finally {
    globalThis.setTimeout = originalSetTimeout;
    globalThis.clearTimeout = originalClearTimeout;
  }
}

function* buffers() {
  const paste = `${csi}200~`;
  const endPaste = `${csi}201~`;
  const st = `${esc}\\`;
  const corpus = {
    escape: esc, doubleEscape: `${esc}${csi}27;1:3u`, alt: `${esc}p`, altEsc: `${esc}${esc}`,
    shiftTab: `${csi}Z`, ss3: `${esc}OA`, linuxF1: `${csi}[A`, home: `${csi}1;5H`,
    kitty: `${csi}97:65:97;2:2u`, kittyText: `${csi}97;1;97:769u`, kittyDuplicate: `${csi}97ua${csi}97u!`,
    kittyBaseOnly: `${csi}97::65ua`, kittyDuplicateModified: `${csi}97;1ua`, xterm: `${csi}27;5;97~`,
    mouseSgr: `${csi}<35;20;5m`, mouseSgrDown: `${csi}<0;1;2M`, mouseX10: `${csi}M !!`,
    mouseX10Utf8: `${csi}M!é漢`, mouseBad: `${csi}<1;2;3;4Mx`,
    paste: `a${paste}line\n\x00é${endPaste}b`, pasteEmpty: `${paste}${endPaste}`, pasteTwice: `${paste}one${endPaste}${paste}two${endPaste}`,
    pasteAfterBrokenCsi: `${csi}12;${paste}ok${endPaste}`, pasteNested: `${paste}x${paste}y${endPaste}z`, pasteUnclosed: `${paste}unterminated${esc}`,
    osc: `${esc}]11;rgb:0/0/0\x07`, oscPalette: `${esc}]4;123;rgb:0/0/0${st}`, oscBadPalette: `${esc}]4;1234;rgb:0/0/0`,
    oscProgram: `${esc}]7501;?3${st}`, dcs: `${esc}P>|terminal${st}`, apc: `${esc}_Gi=1,m=0;OK${st}`, apcBadHeader: `${esc}_G,I=1;OK${st}`,
    oscCancelled: `${esc}]10;rgb:0/0\x18q`, dcsAborted: `${esc}P>|bad${csi}D`, apcSub: `${esc}_Gi=1;half\x1az`,
    oscEscAtEnd: `${esc}]11;rgb:0${esc}`, oscAlt: `${esc}]abc\r`, dcsAlt: `${esc}Pabc`, apcAlt: `${esc}_abc\r`,
    oscBeforePaste: `${esc}]11;${paste}ok${endPaste}`, oscUnclosed: `${esc}]11;rgb:`, csiUnclosed: `${csi}27;5;`, ss3Unclosed: `${esc}O`,
    csiUnusualFinal: `${csi}not-csi`, lf: 'x\n\ry', unicodeBmp: `é漢${esc}é`, unicodeScalar: 'x🙂y',
    invalidUtf8: Buffer.from([0x41, 0xff, 0xf0, 0x9f, 0x42, 0x80]), incompleteUtf8: Buffer.from([0x61, 0xe7, 0xbf]),
    invalidUtf8Widths: Buffer.from([0xc0, 0x80, 0xe0, 0x80, 0x80, 0xed, 0xa0, 0x80, 0xf4, 0x90, 0x80, 0x80, 0xf8, 0x80]),
    incompleteOverlong: Buffer.from([0xe0, 0x80]),
  };
  const process = bytes => ['process', bytes.toString('hex')];
  for (const [name, data] of Object.entries(corpus)) {
    const bytes = Buffer.from(data);
    for (let pos = 0; pos <= bytes.length; pos++) {
      const steps = [process(bytes.subarray(0, pos)), process(bytes.subarray(pos)), ['end'], ['timeout'], ['flush']];
      yield [`${name}/split-${pos}`, {}, steps, captureBuffer(steps, {})];
    }
    const steps = [...bytes].map(byte => process(Buffer.of(byte))).concat([['end'], ['timeout'], ['flush']]);
    yield [`${name}/bytewise`, {}, steps, captureBuffer(steps, {})];
  }
  for (const [name, options, steps] of [
    ['escape-expiry', { timeout: 64, escapeTimeout: 7 }, [process(Buffer.from(esc)), ['timeout'], process(Buffer.from('[A'))]],
    ['sequence-expiry', { timeout: 64, escapeTimeout: 7 }, [process(Buffer.from(csi)), ['timeout'], process(Buffer.from('A'))]],
    ['clear-and-destroy', {}, [process(Buffer.from(paste + 'partial')), ['clear'], process(Buffer.from('1')), process(Buffer.from(csi)), ['destroy'], process(Buffer.from('2')), ['timeout']]],
    ['explicit-flush', {}, [process(Buffer.from(`${esc}]batched\r`)), ['flush'], process(Buffer.from('b')), ['timeout']]],
    ['paste-flush', {}, [process(Buffer.from(paste + 'partial')), ['timeout'], ['flush'], process(Buffer.from(endPaste))]],
    ['utf8-split-while-awaiting-escape', {}, [process(Buffer.from(esc)), process(Buffer.of(0xc3)), ['timeout'], process(Buffer.of(0xa9))]],
  ]) yield [name, options, steps, captureBuffer(steps, options)];
}

function* bindings() {
  const byId = Object.entries(TUI_KEYBINDINGS);
  const codes = ['\t', '\r', '\n', '\x7f', esc, ...[...printable].map(key => key.charCodeAt(0)).map(cp => String.fromCharCode(cp & 31)), ...['A', 'B', 'C', 'D', 'H', 'F', '3~', '5~', '6~', '1;5A', '1;5B', '5;5~', '6;5~', '1;5H', '1;5F', '97;13u', '97;5u'].map(tail => csi + tail), `${esc}b`, `${esc}d`, `${esc}f`, `${esc}y`, `${esc}\x7f`, '\x1f', '\x1d', `${esc}\x1d`];
  const allUser = Object.fromEntries(byId.toReversed().map(([id], i) => [id, [[], 'super+ctrl+a', ['ctrl+a', 'ctrl+a', 'alt+delete']][i % 3]]));
  allUser['unknown.id'] = 'ctrl+a';
  const manager = new KeybindingsManager(TUI_KEYBINDINGS);
  for (const [kind, user] of [['default', {}], ['override', allUser], ['reset', {}]]) {
    manager.setUserBindings(user);
    for (const id of [...byId.map(([id]) => id), 'unknown.id']) {
      const inputs = id.startsWith('tui.editor.deleteChar') ? [...codes, `${csi}127;2u`, `${csi}3;2~`] : codes;
      yield [`${kind}/${id}`, id, user[id] ?? null, [manager.getKeys(id), manager.getDefinition(id) ?? null, inputs.map(code => manager.matches(code, id))], inputs];
    }
    yield [`${kind}/config`, null, user, [manager.getUserBindings(), manager.getResolvedBindings(), manager.getConflicts()]];
  }
  const originalGlobal = getKeybindings();
  yield ['global/default', null, null, originalGlobal.getResolvedBindings()];
  manager.setUserBindings(allUser);
  setKeybindings(manager);
  yield ['global/override', null, allUser, getKeybindings().getResolvedBindings()];
  setKeybindings(originalGlobal);
  const pages = [
    [`${csi}5~`, 4, 10, 3], [`${csi}6~`, 4, 10, 3], [`${csi}5~`, 2, 10, 10], [`${csi}6~`, 2, 10, 10],
    [`${csi}5~`, 2, 0, 10], [`${csi}6~`, 2, 0, 10], ['a', 2, 10, 3], [`${csi}5~`, 5.5, 10, 2.25],
  ];
  for (const [i, args] of pages.entries()) yield [`page/${i}`, null, args, getSelectPageIndex(originalGlobal, ...args) ?? null];
  const definitions = { a: { defaultKeys: 'a' }, 12: { defaultKeys: ['b', 'b'] }, 2: { defaultKeys: [] }, z: { defaultKeys: ['a'] } };
  const user = { a: ['ctrl+a', 'Ctrl+a'], z: 'ctrl+a', 12: 'ctrl+a', 2: 'ctrl+a', other: 'ctrl+a' };
  const custom = new KeybindingsManager(definitions, user);
  yield ['custom/config', null, { definitions, user }, [custom.getUserBindings(), custom.getResolvedBindings(), custom.getConflicts()]];
}

function* editing() {
  const kill = new KillRing();
  for (const [i, args] of [[], ['', false, false], ['one', true, true], ['two', false, false], [' three', false, true], ['zero ', true, true], [], [], [], ['🙂', true, true], ['end', false, false], []].entries()) {
    if (args.length) {
      const [text, prepend, accumulate] = args;
      kill.push(text, { prepend, accumulate });
    } else kill.rotate();
    yield [`kill/${i}`, args, [kill.peek() ?? null, kill.length]];
  }
  const undo = new UndoStack();
  for (const [i, [op, state]] of [['pop'], ['push', { lines: ['untouched', '🙂'], cursor: { row: 1, col: 2 } }], ['push', { lines: ['next'], cursor: { row: 0, col: 1 } }], ['pop'], ['pop'], ['pop'], ['push', { lines: ['cleared'] }], ['clear'], ['pop']].entries()) {
    let popped;
    if (op === 'push') {
      const live = structuredClone(state);
      undo.push(live);
      live.lines[0] = 'changed';
    } else if (op === 'pop') popped = undo.pop();
    else undo.clear();
    yield [`undo/${i}`, [op, state ?? null], [popped ?? null, undo.length]];
  }
}

await write('keys', keyCases());
await write('helpers', helpers());
await write('buffer', buffers());
await write('bindings', bindings());
await write('editing', editing());
