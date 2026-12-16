import { writeFile } from 'node:fs/promises';
import { createDaemonSecretStorage } from '../../../../original/apps/felan/dist/providers/credential-storage.js';

const entries = [];
const storage = createDaemonSecretStorage(async (service, account) => {
  entries.push({ service, account });
  return { getPassword: async () => null };
});
const cases = [];
for (const namespace of ['remote', 'cli-0123456789abcdef0123456789abcdef', 'rust-trial:remote']) {
  const account = 'pat';
  const start = entries.length;
  let error = null;
  try { await storage.read(namespace, account); }
  catch (e) { error = e.message; }
  cases.push({ namespace, account, entries: entries.slice(start), error });
}
await writeFile(new URL('services.json', import.meta.url), JSON.stringify(cases, null, 2) + '\n');
