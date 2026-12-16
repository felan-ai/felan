import {pathToFileURL} from 'node:url';

export const pi = new URL('../../../original/node_modules/.pnpm/@earendil-works+pi-tui@1.10.0/node_modules/@earendil-works/pi-tui/dist/', import.meta.url);
export const load = (name) => import(new URL(`${name}.js`, pi));
export const caseFile = (name) => new URL(name, import.meta.url);
export function requireReferenceVersion() {
    if (process.version !== 'v22.23.4' || new Intl.Segmenter().resolvedOptions().locale !== 'en-US') {
        throw new Error('Use Node 22.23.4 and an en-US locale.');
    }
}
export function directRun(url) {
    return process.argv[1] !== undefined && pathToFileURL(process.argv[1]).href === url;
}
