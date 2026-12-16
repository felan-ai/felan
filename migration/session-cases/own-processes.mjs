import { execFileSync } from 'node:child_process';

/**
 * This process, the processes that started it, and a `caffeinate` that one of them keeps.
 * A script that started a recorder, such as the verification, is not another comparison that
 * uses the same runtime directory. `caffeinate -i script` on macOS replaces itself by the
 * script and leaves a child that still shows the script's command line.
 */
export function ownProcesses() {
  const rows = new Map();
  for (const line of execFileSync('/bin/ps', ['-Aww', '-o', 'pid=,ppid=,comm='], { encoding: 'utf8', maxBuffer: 64 << 20 }).split('\n')) {
    const match = /^\s*(\d+)\s+(\d+)\s+(.*)$/.exec(line);
    if (match) rows.set(Number(match[1]), { parent: Number(match[2]), program: match[3].trim() });
  }
  const own = new Set();
  for (let pid = process.pid; pid > 1 && !own.has(pid); pid = rows.get(pid)?.parent) own.add(pid);
  for (const [pid, { parent, program }] of rows) {
    if (own.has(parent) && /(?:^|\/)caffeinate$/.test(program)) own.add(pid);
  }
  return own;
}
