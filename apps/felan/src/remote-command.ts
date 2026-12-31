import { SessionClient } from './client/client.js';
import { clientDaemonTarget } from './client-application.js';
import { FELAN_VERSION } from './version.js';

const usage = `Usage: felan remote [status|workspace [off|view|control]]
  off      Block workspace access from other devices.
  view     Allow read-only access to Files, Changes, existing terminal output, and the browser.
  control  Also allow terminal control, Git changes, and browser input.`;

export async function runRemoteCommand(args: readonly string[], io: { writeOutput(line: string): void; writeError(line: string): void },
  createClient = () => new SessionClient({ target: clientDaemonTarget({}), kind: 'headless', clientVersion: FELAN_VERSION, reconnectAttempts: 0 })): Promise<number> {
  const [action = 'status', access, ...extra] = args;
  if ((action === '--help' || action === '-h') && args.length === 1) { io.writeOutput(usage); return 0; }
  const setting = access === 'off' || access === 'view' || access === 'control';
  const valid = action === 'status' && access === undefined || action === 'workspace' && (access === undefined || setting);
  if (!valid || extra.length) {
    io.writeError(usage); return 1;
  }
  const client = createClient();
  try {
    await client.connect();
    const reply = setting
      ? await client.request('remote.configure', { action: 'workspace', access })
      : await client.request('remote.status', {});
    if (reply.outcome !== 'accepted') { io.writeError(reply.error.message); return 1; }
    const { state, share, workspaceAccess } = reply.result;
    if (action === 'status') io.writeOutput(`Remote: ${state}\nShare: ${share}`);
    if (workspaceAccess === undefined && action === 'workspace') {
      io.writeError('This daemon does not report workspace access.'); return 1;
    }
    io.writeOutput(`Workspace access: ${workspaceAccess ?? 'unsupported'}`);
    return 0;
  } catch (error) {
    io.writeError(error instanceof Error ? error.message : 'Could not connect to the local daemon.');
    return 1;
  } finally { client.close(); }
}
