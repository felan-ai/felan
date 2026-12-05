import { resolveDaemonTarget } from '../apps/daemon/dist/daemon/target.js';

resolveDaemonTarget(JSON.parse(process.argv[2]));
await import('../apps/felan/dist/daemon-host.js');
