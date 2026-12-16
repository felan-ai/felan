import { writeFileSync } from 'node:fs';
import { joinOlderHistory } from '../../../../original/apps/felan/dist/client/history-join.js';

const entry = (entryId, id = entryId) => ({ id, entryId });
const cases = [
  { name: 'live_append', older: [entry('a')], retained: [entry('b'), entry('c'), entry('d')], seam: 'b' },
  { name: 'branch_change_drops_seam', older: [entry('a')], retained: [entry('alternate')], seam: 'b' },
  { name: 'restart_replaces_overlapping_message_ids', older: [entry('a', 'new-a'), entry('b', 'new-b')],
    retained: [entry('a', 'old-a'), entry('b', 'old-b'), entry('c')], seam: 'retired' },
  { name: 'empty_snapshot', older: [entry('a')], retained: [] },
];
const reference = cases.map(test => ({ ...test, expected: joinOlderHistory(test.older, test.retained, test.seam) ?? null }));
writeFileSync(process.argv[2] ?? new URL('./cases.json', import.meta.url), JSON.stringify(reference, null, 2) + '\n');
