import m1 from './m1.mjs';
import k2 from './k2.mjs';

import k3 from './k3.mjs';

import k5 from './k5.mjs';
import k7 from './k7.mjs';
import k7b, { dependencyNavigation } from './k7b.mjs';
import startupLogin from './startup-login.mjs';
import k4 from './k4.mjs';
import k6 from './k6.mjs';
import m3 from './m3.mjs';
import mermaid from './mermaid.mjs';
import shortcuts from './shortcuts.mjs';
import v8 from './v8.mjs';
import { root as liveRootHistory } from './history/catalog.mjs';
import * as v12a from './v12a.mjs';
import * as v12b from './v12b.mjs';
import * as v12c from './v12c.mjs';
import * as v13 from './v13.mjs';
import * as v19 from './v19.mjs';
import * as v21 from './v21.mjs';

const later = kind => [v12a, v12b, v12c, v13, v19, v21].flatMap(group => group[kind] ?? []);
const loginNavigation = m3.find(scenario => scenario.id === 'm3-login-nav');
const original = [...m1, ...k2, ...k3, ...k5, ...k7, ...k7b, ...startupLogin, ...mermaid, ...shortcuts, ...v8, liveRootHistory, loginNavigation, ...later('original')];
export default original;

export function scenariosForHost(kind) {
  if (kind === 'm1') return [...original, ...later('m1')];
  if (kind === 'k4') return [...original, ...k4, ...k6, ...later('k4')];
  return [...original, ...k4, ...k6, ...later('k4'), ...m3.filter(scenario => scenario !== loginNavigation), dependencyNavigation, ...later('full')];
}
