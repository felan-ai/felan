import m1 from './m1.mjs';
import k2 from './k2.mjs';

import k3 from './k3.mjs';

import k5 from './k5.mjs';
import k7 from './k7.mjs';
import k7b, { dependencyNavigation } from './k7b.mjs';
import k4 from './k4.mjs';
import k6 from './k6.mjs';
import m3 from './m3.mjs';
import mermaid from './mermaid.mjs';
import shortcuts from './shortcuts.mjs';
import v8 from './v8.mjs';
import { root as liveRootHistory } from './history/catalog.mjs';

const original = [...m1, ...k2, ...k3, ...k5, ...k7, ...k7b, ...mermaid, ...shortcuts, ...v8, liveRootHistory];
export default original;

export function scenariosForHost(kind) {
  if (kind === 'm1') return original;
  if (kind === 'k4') return [...original, ...k4, ...k6];
  return [...original, ...k4, ...k6, ...m3, dependencyNavigation];
}
