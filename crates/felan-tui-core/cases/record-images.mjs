import {homedir} from 'node:os';
import {closeSync, openSync, writeSync} from 'node:fs';
import {caseFile, load, requireReferenceVersion} from './reference.mjs';

requireReferenceVersion();
const image = await load('terminal-image');
const cwdHome = '/home/example';
if (homedir() !== cwdHome) throw new Error('Run with HOME=/home/example.');
const out = openSync(caseFile('images.jsonl'), 'w');
const originalEnvironment = process.env;
const originalPlatform = Object.getOwnPropertyDescriptor(process, 'platform');
process.env = {HOME: cwdHome};
function write(fn, args, value) { writeSync(out, JSON.stringify([fn, args, value ?? null]) + '\n'); }
function call(fn, ...args) { write(fn, args, image[fn](...args)); }
const samples = [
    {}, {TERM: 'xterm-direct'}, {COLORTERM: '24BIT'}, {COLORTERM: 'truecolor'}, {TERM: 'xterm-256color'}, {TERM: 'Vt100'},
    {TERM_PROGRAM: 'HeRdR', ITERM_SESSION_ID: 'outer'}, {TERM_PROGRAM: 'rex'}, {TERM_PROGRAM: 'kitty'}, {KITTY_WINDOW_ID: '1'},
    {TERM_PROGRAM: 'orca'}, {TERM_PROGRAM: 'orca', ORCA_IMAGE_PROTOCOL: 'kitty'}, {TERM_PROGRAM: 'ORCA', ORCA_IMAGE_PROTOCOL: 'KITTY'},
    {TERM: 'xterm-ghostty'}, {GHOSTTY_RESOURCES_DIR: '/fake/path'}, {WEZTERM_PANE: '2'}, {TERM_PROGRAM: 'warpterminal'},
    {WARP_SESSION_ID: 'abc'}, {WARP_TERMINAL_SESSION_UUID: 'x'}, {TERM_PROGRAM: 'iterm.app'}, {ITERM_SESSION_ID: 'abc'},
    {WT_SESSION: 'fake'}, {TERM_PROGRAM: 'VSCode'}, {TERM_PROGRAM: 'zed'}, {TERM: 'Alacritty'}, {ALACRITTY_WINDOW_ID: '0'},
    {TERMINAL_EMULATOR: 'JetBrains-JediTerm'}, {TERM: 'screen-256color', TERM_PROGRAM: 'rex'}, {TERM: 'screen-direct'},
    {TERM: 'tmux-256color'}, {TMUX: 'fake', TERM_PROGRAM: 'kitty'}, {TMUX: 'fake', PI_HYPERLINKS: '1', PI_IMAGE_PROTOCOL: 'ITERM2'},
    {TERM: 'TMUX-direct', PI_HYPERLINKS: '0', PI_TRUE_COLOR: '0', PI_IMAGE_PROTOCOL: 'KiTtY'}, {KITTY_WINDOW_ID: '3', PI_IMAGE_PROTOCOL: 'none'},
    {KITTY_WINDOW_ID: '3', PI_IMAGE_PROTOCOL: '0'}, {PI_IMAGE_PROTOCOL: 'typo', PI_HYPERLINKS: 'true', PI_TRUE_COLOR: '1'},
];
function recordCapabilities(samples) {
    for (const variables of samples) {
        process.env = {HOME: cwdHome, ...variables};
        for (const platform of ['darwin', 'win32']) {
            Object.defineProperty(process, 'platform', {...originalPlatform, value: platform});
            for (const answer of [false, true]) {
                let probes = 0;
                const caps = image.detectCapabilities(() => { probes++; return answer; });
                write('detectCapabilities', [variables, platform, answer], {caps, probes});
                call('getTerminalColorMode', caps);
            }
        }
    }
    Object.defineProperty(process, 'platform', originalPlatform);
}
try {
    recordCapabilities(samples);
    process.env = {HOME: cwdHome, TERM_PROGRAM: 'kitty'};
    call('resetCapabilitiesCache');
    write('getCapabilities', [{TERM_PROGRAM: process.env.TERM_PROGRAM}], image.getCapabilities());
    process.env.TERM_PROGRAM = 'iterm.app';
    write('getCapabilities', [{TERM_PROGRAM: process.env.TERM_PROGRAM}], image.getCapabilities());
    call('setCapabilityOverrides', {images: null, trueColor: false});
    write('getCapabilities', [{TERM_PROGRAM: process.env.TERM_PROGRAM}], image.getCapabilities());
    call('setCapabilities', {images: 'kitty', trueColor: true, hyperlinks: true});
    write('getCapabilities', [{TERM_PROGRAM: process.env.TERM_PROGRAM}], image.getCapabilities());
    call('setCapabilityOverrides', {images: null, trueColor: false});
    write('getCapabilities', [{TERM_PROGRAM: process.env.TERM_PROGRAM}], image.getCapabilities());
    call('resetCapabilitiesCache');
    write('getCapabilities', [{TERM_PROGRAM: process.env.TERM_PROGRAM}], image.getCapabilities());
    call('setCapabilityOverrides', {});
    write('getCapabilities', [{TERM_PROGRAM: process.env.TERM_PROGRAM}], image.getCapabilities());

    call('getCellDimensions');
    const cells = {widthPx: 8, heightPx: 17};
    call('setCellDimensions', cells);
    call('getCellDimensions');
    const dimensionCases = [{widthPx: 0, heightPx: 0}, {widthPx: 640, heightPx: 120}, {widthPx: 120, heightPx: 640}, {widthPx: 321, heightPx: 189}, {widthPx: 1, heightPx: 1}, {widthPx: 12345, heightPx: 63535}];
    for (const dimensions of dimensionCases) {
        for (const width of [0, 1, 15, 55.8, 120]) {
            call('calculateImageRows', dimensions, width, cells);
            for (const height of [null, 0, 6, 18.5]) {
                for (const optimize of [false, true]) {
                    write('calculateImageCellSize', [dimensions, width, height, cells, optimize], image.calculateImageCellSize(dimensions, width, height ?? undefined, cells, optimize));
                }
            }
        }
    }
    const random = Math.random;
    try {
        for (const sample of [0, 0.00001, 0.25, 0.7, 0.9999999999999999]) {
            Math.random = () => sample;
            write('allocateImageId', [sample], image.allocateImageId());
        }
    } finally { Math.random = random; }
    for (const payload of ['', 'aGVsbG8=', 'aA==', 'a', 'ab', '==', 'a GVs bG8=', 'aG_0-', 'a'.repeat(4095), 'A'.repeat(4096), 'B'.repeat(4097), 'A'.repeat(8192), 'a'.repeat(8200)]) {
        for (const opts of [{}, {columns: 12, rows: 4, imageId: 55, moveCursor: false}, {columns: 0, rows: 0, imageId: 0}]) call('encodeKitty', payload, opts);
        for (const opts of [{}, {width: 4, height: '50%', inline: false, name: '画像.png', preserveAspectRatio: false}, {width: 'auto', height: 'auto', name: ''}]) call('encodeITerm2', payload, opts);
    }
    for (const i of [1, 123, 2147483647]) call('deleteKittyImage', i);
    call('deleteAllKittyImages');
    call('deleteAllKittyPlacements');
    const png = Buffer.alloc(24); png.set([0x89, 0x50, 0x4e, 0x47]); png.writeUInt32BE(1234, 16); png.writeUInt32BE(0xf3344556, 20);
    const jpeg = Buffer.from([255, 216, 255, 224, 0, 2, 255, 194, 0, 0, 8, 2, 0, 0, 10, 0, 0]);
    const gif = Buffer.from('GIF89a\x34\x12\x78\x56', 'latin1');
    const webps = ['VP8 ', 'VP8L', 'VP8X', 'foo '].map((sig) => {
        const bytes = Buffer.alloc(30, 0x66); bytes.write('RIFF', 0); bytes.write('WEBP', 8); bytes.write(sig, 12); return bytes;
    });
    for (const [kind, type, buffers] of [['Png', 'image/png', [png]], ['Jpeg', 'image/jpeg', [jpeg]], ['Gif', 'image/gif', [gif]], ['Webp', 'image/webp', webps]]) {
        for (const buf of buffers) {
            const full = buf.toString('base64');
            for (const data of ['', full, buf.toString('base64url'), buf.subarray(0, -1).toString('base64'), `${full.slice(0, 3)} \t!${full.slice(3)}`, 'Zm9v', `=${full}`]) {
                call(`get${kind}Dimensions`, data);
                call('getImageDimensions', data, type);
                call('getImageDimensions', data, 'application/octet-stream');
            }
        }
    }
    for (const protocol of ['kitty', 'iterm2', null]) {
        const caps = {images: protocol, trueColor: true, hyperlinks: protocol !== null};
        call('setCapabilities', caps);
        for (const dim of dimensionCases) {
            for (const opts of [{}, {imageId: 18, maxWidthCells: 14, maxHeightCells: 6, moveCursor: false}, {imageId: 42, preserveAspectRatio: false}, {imageId: 0}]) call('renderImage', 'aGVsbG8=', dim, opts);
        }
        for (const name of ['', '/home/example/image.png', '/home/example', '/home/unrelated/%_ !.png', 'some/relative.gif']) {
            write('imageFallback', ['image/png', dimensionCases[3], name, cwdHome], image.imageFallback('image/png', dimensionCases[3], name));
        }
    }
    for (const url of ['', 'https://example.test/界', 'file:///home/example/image.png', 'a'.repeat(8192), '😀'.repeat(4097), 'bad\x07url']) call('hyperlink', 'text', url);
    call('getMaxKittyImageRows');
    call('registerKittyImageMetadata', {imageId: 5, columns: 7, rows: 10, widthPx: 66, heightPx: 240});
    const kitty = image.encodeKitty('abcd', {imageId: 5, rows: 0});
    const kittyLarge = image.encodeKitty('a'.repeat(7000), {imageId: 5, rows: 5, columns: 10, moveCursor: false});
    call('getMaxKittyImageRows');
    for (const line of ['line', 'prefix' + kitty + 'suffix', kittyLarge, '\x1b_Gi=5,c=4,r=7,m=1;aaa\x1b\\', '\x1b_Gunterminated', '\x1b_Gi=1;Z\x1b\\', '\x1b_Gi=5,y=48,r=3;ab\x1b\\', '\x1b_Gi=5,有;🖼️\x1b\\', '\x1b_Gnot-valid', '界\x1b[3A' + image.encodeITerm2('abc', {width: 3}), '🌻' + image.encodeITerm2('abc', {width: 'auto'})]) {
        for (const fn of ['isImageLine', 'getImageLineExtent', 'stripImageSequences', 'getKittyImageMetadata', 'getKittyImagePlacementRows', 'getKittyImagePlacement']) call(fn, line);
        for (const [hidden, visible] of [[-1, 6], [0, 10], [0, 8], [2, 3], [9, 20], [10, 7], [2, 0]]) call('cropKittyImageLine', line, hidden, visible);
    }
    for (let id = 100; id <= 1100; id++) call('registerKittyImageMetadata', {imageId: id, columns: 1, rows: id % 17, widthPx: 9, heightPx: 18});
    for (const id of [5, 100, 101, 105, 1100]) call('getKittyImageMetadata', `\x1b_Gi=${id};x\x1b\\`);
    call('getMaxKittyImageRows');
    recordCapabilities([
        {TERM: 'screen-256color', COLORTERM: 'truecolor', TERM_PROGRAM: 'kitty'},
        {TERM: 'screen-256color', COLORTERM: '24BIT', PI_TRUE_COLOR: '1'},
        {TERM: 'screen-direct', COLORTERM: 'truecolor'},
        {TERM: 'screen-direct', COLORTERM: 'truecolor', PI_TRUE_COLOR: '0'},
    ]);
} finally {
    process.env = originalEnvironment;
    Object.defineProperty(process, 'platform', originalPlatform);
    closeSync(out);
}
