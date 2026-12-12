import { execFileSync } from 'node:child_process';

/**
 * This process and the processes that started it. A script that started a recorder, such as
 * the verification, is not another comparison that uses the same runtime directory.
 */
export function ownProcesses() {
  const parents = new Map();
  for (const line of execFileSync('/bin/ps', ['-Aww', '-o', 'pid=,ppid='], { encoding: 'utf8' }).split('\n')) {
    const [pid, parent] = line.trim().split(/\s+/).map(Number);
    if (pid) parents.set(pid, parent);
  }
  const own = new Set();
  for (let pid = process.pid; pid > 1 && !own.has(pid); pid = parents.get(pid)) own.add(pid);
  return own;
}
